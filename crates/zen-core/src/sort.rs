use crate::i18n::tr;
use crate::{Entry, EntryKind};
use chrono::{DateTime, Datelike, Local};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SortColumn {
    Name,
    Modified,
    Type,
    Size,
    /// Search results: the relative location (sorts by folder, then name).
    Folder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SortSpec {
    pub column: SortColumn,
    pub ascending: bool,
}

impl Default for SortSpec {
    fn default() -> Self {
        Self { column: SortColumn::Name, ascending: true }
    }
}

impl SortSpec {
    /// Clicking a header: same column flips direction, new column sorts ascending.
    pub fn toggled(self, column: SortColumn) -> Self {
        if self.column == column {
            Self { column, ascending: !self.ascending }
        } else {
            Self { column, ascending: true }
        }
    }

    /// Folders always first; then by column (direction applied); ties broken by natural name.
    pub fn compare(&self, a: &Entry, b: &Entry) -> Ordering {
        let fa = a.kind == EntryKind::Dir;
        let fb = b.kind == EntryKind::Dir;
        if fa != fb {
            return fb.cmp(&fa);
        }
        let name = || natord::compare_ignore_case(a.file_name(), b.file_name());
        let primary = match self.column {
            SortColumn::Name => name(),
            SortColumn::Folder => natord::compare_ignore_case(&a.name, &b.name),
            SortColumn::Modified => a.modified.cmp(&b.modified),
            SortColumn::Size => a.size.cmp(&b.size),
            SortColumn::Type => a.type_label().cmp(&b.type_label()),
        };
        let primary = if self.ascending { primary } else { primary.reverse() };
        primary.then_with(name)
    }

    pub fn sort(&self, entries: &mut [Entry]) {
        entries.sort_by(|a, b| self.compare(a, b));
    }

    /// Index at which `e` should be inserted to keep `entries` sorted.
    pub fn insertion_index(&self, entries: &[Entry], e: &Entry) -> usize {
        entries.partition_point(|x| self.compare(x, e) != Ordering::Greater)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GroupBy {
    #[default]
    None,
    Type,
    DateModified,
    Size,
}

impl GroupBy {
    /// Group heading for `e`, plus an ordering rank so groups sort sensibly.
    pub fn key(&self, e: &Entry, now: SystemTime) -> Option<(u8, String)> {
        match self {
            GroupBy::None => None,
            GroupBy::Type => Some((0, e.type_label())),
            GroupBy::Size => Some(size_group(e)),
            GroupBy::DateModified => Some(date_group(e.modified, now)),
        }
    }
}

fn size_group(e: &Entry) -> (u8, String) {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;
    if e.kind == EntryKind::Dir {
        return (0, tr("Folders").into());
    }
    let (rank, label) = match e.size {
        0 => (1, tr("Empty (0 KB)")),
        s if s < 16 * KB => (2, tr("Tiny (0 - 16 KB)")),
        s if s < MB => (3, tr("Small (16 KB - 1 MB)")),
        s if s < 128 * MB => (4, tr("Medium (1 - 128 MB)")),
        s if s < GB => (5, tr("Large (128 MB - 1 GB)")),
        s if s < 4 * GB => (6, tr("Huge (1 - 4 GB)")),
        _ => (7, tr("Gigantic (> 4 GB)")),
    };
    (rank, label.into())
}

fn date_group(modified: Option<SystemTime>, now: SystemTime) -> (u8, String) {
    let Some(m) = modified else { return (9, tr("Unknown").into()) };
    let m: DateTime<Local> = m.into();
    let n: DateTime<Local> = now.into();
    let days = (n.date_naive() - m.date_naive()).num_days();
    let weekday = n.weekday().num_days_from_monday() as i64;
    let (rank, label) = if days < 0 {
        (0, tr("In the future"))
    } else if days == 0 {
        (1, tr("Today"))
    } else if days == 1 {
        (2, tr("Yesterday"))
    } else if days <= weekday {
        (3, tr("Earlier this week"))
    } else if days <= weekday + 7 {
        (4, tr("Last week"))
    } else if m.year() == n.year() && m.month() == n.month() {
        (5, tr("Earlier this month"))
    } else if m.year() == n.year() {
        (6, tr("Earlier this year"))
    } else {
        (7, tr("A long time ago"))
    };
    (rank, label.into())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub show_hidden: bool,
    /// Case-insensitive substring match on the name; empty matches everything.
    pub query: String,
}

impl Filter {
    pub fn matches(&self, e: &Entry) -> bool {
        if !self.show_hidden && e.flags.hidden {
            return false;
        }
        if self.query.is_empty() {
            return true;
        }
        e.name.to_lowercase().contains(&self.query.to_lowercase())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EntryFlags;
    use compact_str::CompactString;
    use std::time::Duration;

    fn e(name: &str, kind: EntryKind, size: u64) -> Entry {
        Entry {
            name: CompactString::from(name),
            ext: CompactString::from(
                std::path::Path::new(name).extension().and_then(|x| x.to_str()).unwrap_or(""),
            ),
            kind,
            size,
            modified: None,
            created: None,
            flags: EntryFlags { hidden: name.starts_with('.'), ..Default::default() },
        }
    }

    fn names(v: &[Entry]) -> Vec<&str> {
        v.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn natural_sort_folders_first() {
        let mut v = vec![
            e("file10.txt", EntryKind::File, 1),
            e("Zeta", EntryKind::Dir, 0),
            e("file2.txt", EntryKind::File, 1),
            e("alpha", EntryKind::Dir, 0),
            e("File1.txt", EntryKind::File, 1),
        ];
        SortSpec::default().sort(&mut v);
        assert_eq!(names(&v), ["alpha", "Zeta", "File1.txt", "file2.txt", "file10.txt"]);
    }

    #[test]
    fn search_results_sort_by_file_name_or_folder() {
        let mut v = vec![
            e("b/zeta.c", EntryKind::File, 1),
            e("a/beta.c", EntryKind::File, 1),
            e("c/alpha.c", EntryKind::File, 1),
        ];
        SortSpec::default().sort(&mut v);
        assert_eq!(names(&v), ["c/alpha.c", "a/beta.c", "b/zeta.c"]);
        SortSpec { column: SortColumn::Folder, ascending: true }.sort(&mut v);
        assert_eq!(names(&v), ["a/beta.c", "b/zeta.c", "c/alpha.c"]);
    }

    #[test]
    fn descending_size_keeps_folders_first() {
        let mut v = vec![
            e("small", EntryKind::File, 1),
            e("dir", EntryKind::Dir, 0),
            e("big", EntryKind::File, 100),
        ];
        SortSpec { column: SortColumn::Size, ascending: false }.sort(&mut v);
        assert_eq!(names(&v), ["dir", "big", "small"]);
    }

    #[test]
    fn toggle_and_insertion_index() {
        let s = SortSpec::default().toggled(SortColumn::Name);
        assert!(!s.ascending);
        let s2 = s.toggled(SortColumn::Size);
        assert_eq!(s2, SortSpec { column: SortColumn::Size, ascending: true });

        let mut v = vec![e("a", EntryKind::File, 0), e("c", EntryKind::File, 0)];
        SortSpec::default().sort(&mut v);
        let idx = SortSpec::default().insertion_index(&v, &e("b", EntryKind::File, 0));
        assert_eq!(idx, 1);
    }

    #[test]
    fn filter_hidden_and_query() {
        let f = Filter::default();
        assert!(!f.matches(&e(".git", EntryKind::Dir, 0)));
        let f = Filter { show_hidden: true, query: "REP".into() };
        assert!(f.matches(&e("report.pdf", EntryKind::File, 0)));
        assert!(!f.matches(&e("notes.md", EntryKind::File, 0)));
    }

    #[test]
    fn groups() {
        let now = SystemTime::now();
        let mut today = e("a", EntryKind::File, 10);
        today.modified = Some(now);
        assert_eq!(GroupBy::DateModified.key(&today, now).unwrap().1, "Today");
        let mut old = today.clone();
        old.modified = Some(now - Duration::from_secs(86400 * 800));
        assert_eq!(GroupBy::DateModified.key(&old, now).unwrap().1, "A long time ago");
        assert_eq!(GroupBy::Size.key(&today, now).unwrap().1, "Tiny (0 - 16 KB)");
        assert!(GroupBy::None.key(&today, now).is_none());
    }
}
