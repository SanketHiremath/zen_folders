use crate::query::{DateFilter, Kind, Query, SizeFilter};
use chrono::{DateTime, Datelike, Duration as CDuration, Local};
use std::time::SystemTime;
use zen_core::{Entry, EntryKind};

const MB: u64 = 1024 * 1024;
const GB: u64 = 1024 * MB;

/// Simple anchored glob with `*` and `?` (case-insensitive inputs expected).
fn glob(pat: &[char], s: &[char]) -> bool {
    let (mut p, mut i) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while i < s.len() {
        if p < pat.len() && (pat[p] == '?' || pat[p] == s[i]) {
            p += 1;
            i += 1;
        } else if p < pat.len() && pat[p] == '*' {
            star = Some(p);
            mark = i;
            p += 1;
        } else if let Some(sp) = star {
            p = sp + 1;
            mark += 1;
            i = mark;
        } else {
            return false;
        }
    }
    while p < pat.len() && pat[p] == '*' {
        p += 1;
    }
    p == pat.len()
}

fn name_matches(term: &str, name_lower: &str) -> bool {
    if term.contains(['*', '?']) {
        let p: Vec<char> = term.chars().collect();
        let s: Vec<char> = name_lower.chars().collect();
        glob(&p, &s)
    } else {
        name_lower.contains(term)
    }
}

fn kind_matches(k: Kind, e: &Entry) -> bool {
    match k {
        Kind::Folder => e.kind == EntryKind::Dir,
        _ => e.kind != EntryKind::Dir && k.exts().contains(&e.ext.as_str()),
    }
}

fn size_matches(f: SizeFilter, e: &Entry) -> bool {
    if e.kind == EntryKind::Dir {
        return false;
    }
    let s = e.size;
    match f {
        SizeFilter::Gt(n) => s > n,
        SizeFilter::Ge(n) => s >= n,
        SizeFilter::Lt(n) => s < n,
        SizeFilter::Le(n) => s <= n,
        SizeFilter::Empty => s == 0,
        SizeFilter::Small => s > 0 && s < MB,
        SizeFilter::Large => (128 * MB..GB).contains(&s),
        SizeFilter::Huge => s >= GB,
    }
}

fn date_matches(f: DateFilter, modified: Option<SystemTime>, now: SystemTime) -> bool {
    let Some(m) = modified else { return false };
    let m: DateTime<Local> = m.into();
    let n: DateTime<Local> = now.into();
    let (md, nd) = (m.date_naive(), n.date_naive());
    match f {
        DateFilter::Today => md == nd,
        DateFilter::ThisWeek => {
            let monday = nd - CDuration::days(nd.weekday().num_days_from_monday() as i64);
            md >= monday && md <= nd
        }
        DateFilter::ThisMonth => md.year() == nd.year() && md.month() == nd.month(),
        DateFilter::ThisYear => md.year() == nd.year(),
        DateFilter::After(d) => md > d,
        DateFilter::Before(d) => md < d,
    }
}

/// True if `path` carries every tag in `q.tags` (reads the tag xattr; call after cheaper filters).
pub fn has_tags(q: &Query, path: &std::path::Path) -> bool {
    if q.tags.is_empty() {
        return true;
    }
    let tags = zen_core::tags::read(path);
    q.tags.iter().all(|want| tags.iter().any(|t| t.name.eq_ignore_ascii_case(want)))
}

/// Does `e` satisfy every name/metadata criterion of `q`? (Content is checked separately.)
/// Uses the *file name* (last path component of `e.name`) for name terms.
pub fn matches(q: &Query, e: &Entry, now: SystemTime) -> bool {
    let file_name = e.name.rsplit('/').next().unwrap_or(&e.name).to_lowercase();
    if !q.terms.iter().all(|t| name_matches(t, &file_name)) {
        return false;
    }
    if !q.kinds.is_empty() && !q.kinds.iter().any(|k| kind_matches(*k, e)) {
        return false;
    }
    if !q.exts.is_empty() && (e.kind == EntryKind::Dir || !q.exts.iter().any(|x| *x == e.ext.as_str())) {
        return false;
    }
    if let Some(s) = q.size {
        if !size_matches(s, e) {
            return false;
        }
    }
    if let Some(d) = q.modified {
        if !date_matches(d, e.modified, now) {
            return false;
        }
    }
    if q.content.is_some() && e.kind != EntryKind::File {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use compact_str::CompactString;
    use std::time::Duration;

    fn e(name: &str, kind: EntryKind, size: u64, age_days: u64) -> Entry {
        let ext = name.rsplit_once('.').map(|x| x.1.to_lowercase()).unwrap_or_default();
        Entry {
            name: CompactString::from(name),
            ext: CompactString::from(if kind == EntryKind::Dir { String::new() } else { ext }),
            kind,
            size,
            modified: Some(SystemTime::now() - Duration::from_secs(age_days * 86400)),
            created: None,
            flags: Default::default(),
        }
    }

    #[test]
    fn names_and_globs() {
        let now = SystemTime::now();
        let f = e("src/drivers/pir_sensor.c", EntryKind::File, 10, 0);
        assert!(matches(&Query::parse("pir"), &f, now));
        assert!(matches(&Query::parse("PIR sensor"), &f, now));
        assert!(!matches(&Query::parse("drivers"), &f, now), "folder part of rel path isn't the name");
        assert!(matches(&Query::parse("pir*.c"), &f, now));
        assert!(matches(&Query::parse("pir_?ensor.c"), &f, now));
        assert!(!matches(&Query::parse("*.h"), &f, now));
    }

    #[test]
    fn kinds_ext_size_dates() {
        let now = SystemTime::now();
        let img = e("a.HEIC".to_lowercase().as_str(), EntryKind::File, 3 * MB, 0);
        let dir = e("photos", EntryKind::Dir, 0, 400);
        let big = e("disk.iso", EntryKind::File, 2 * GB, 40);
        assert!(matches(&Query::parse("kind:image"), &img, now));
        assert!(!matches(&Query::parse("kind:image"), &dir, now));
        assert!(matches(&Query::parse("kind:folder"), &dir, now));
        assert!(matches(&Query::parse("kind:video,archive"), &big, now));
        assert!(matches(&Query::parse("ext:iso,img"), &big, now));
        assert!(!matches(&Query::parse("ext:iso"), &dir, now));
        assert!(matches(&Query::parse("size:huge"), &big, now));
        assert!(matches(&Query::parse("size:>1MB size:<5MB"), &img, now));
        assert!(!matches(&Query::parse("size:small"), &dir, now));
        assert!(matches(&Query::parse("modified:today"), &img, now));
        assert!(!matches(&Query::parse("modified:thisyear"), &dir, now) || dir.modified.is_none());
        assert!(matches(&Query::parse("modified:<2100-01-01"), &dir, now));
        assert!(!matches(&Query::parse("content:x"), &dir, now), "content search only matches files");
    }
}
