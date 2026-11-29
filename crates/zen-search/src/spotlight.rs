use crate::folder::{content_matcher, content_matches, searcher};
use crate::{filter, Hit, Kind, Query, SearchEvent, Summary, MAX_CONTENT_BYTES, MAX_RESULTS};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};
use zen_core::{Entry, EntryKind};

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn uti(k: Kind) -> &'static [&'static str] {
    match k {
        Kind::Image => &["public.image"],
        Kind::Video => &["public.movie"],
        Kind::Audio => &["public.audio"],
        Kind::Document => &["public.composite-content", "com.adobe.pdf", "public.presentation", "public.spreadsheet", "public.plain-text"],
        Kind::Code => &["public.source-code", "public.script"],
        Kind::Archive => &["public.archive", "com.apple.disk-image"],
        Kind::Folder => &["public.folder"],
    }
}

/// Builds an `mdfind` query string, or `None` if the query has nothing Spotlight can narrow on
/// (size/date alone would enumerate the whole disk).
pub fn mdfind_query(q: &Query) -> Option<String> {
    let mut parts = Vec::new();
    for t in &q.terms {
        let pat = if t.contains(['*', '?']) { esc(t) } else { format!("*{}*", esc(t)) };
        parts.push(format!("kMDItemFSName == \"{pat}\"cd"));
    }
    if let Some(c) = &q.content {
        parts.push(format!("kMDItemTextContent == \"{}\"cdw", esc(c)));
    }
    if !q.kinds.is_empty() {
        let any: Vec<String> = q.kinds.iter().flat_map(|k| uti(*k)).map(|u| format!("kMDItemContentTypeTree == \"{u}\"")).collect();
        parts.push(format!("({})", any.join(" || ")));
    }
    for tag in &q.tags {
        parts.push(format!("kMDItemUserTags == \"{}\"cd", esc(tag)));
    }
    if !q.exts.is_empty() {
        let any: Vec<String> = q.exts.iter().map(|e| format!("kMDItemFSName == \"*.{}\"c", esc(e))).collect();
        parts.push(format!("({})", any.join(" || ")));
    }
    (!parts.is_empty()).then(|| parts.join(" && "))
}

/// System and support locations Finder also leaves out of search results by default.
fn is_noise(p: &Path, show_hidden: bool) -> bool {
    let home = zen_core::paths::home();
    let roots = [
        PathBuf::from("/System"),
        PathBuf::from("/Library"),
        PathBuf::from("/private"),
        PathBuf::from("/usr"),
        PathBuf::from("/bin"),
        PathBuf::from("/sbin"),
        PathBuf::from("/opt"),
        PathBuf::from("/cores"),
        home.join("Library"),
    ];
    if roots.iter().any(|r| p.starts_with(r)) {
        return true;
    }
    !show_hidden && p.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
}

fn tilde(p: &Path) -> String {
    let home = zen_core::paths::home();
    match p.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => p.display().to_string(),
    }
}

/// Searches the whole Mac with Spotlight. Results use `/` as their base: `entry.name` is the
/// path without its leading slash. Blocks until done or cancelled (the `mdfind` child is killed).
pub fn search_spotlight(q: &Query, opts: crate::SearchOpts, cancel: &AtomicBool, mut sink: impl FnMut(SearchEvent)) {
    let started = Instant::now();
    let Some(query) = mdfind_query(q) else {
        sink(SearchEvent::Error("Add a name, kind, extension or content term to search this Mac.".into()));
        return;
    };
    let mut child = match Command::new("/usr/bin/mdfind").arg("-0").arg(&query).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() {
        Ok(c) => c,
        Err(e) => {
            sink(SearchEvent::Error(format!("Spotlight search unavailable: {e}")));
            return;
        }
    };
    let Some(mut out) = child.stdout.take() else {
        let _ = child.kill();
        sink(SearchEvent::Error("Spotlight search unavailable".into()));
        return;
    };
    let (tx, rx) = mpsc::channel::<PathBuf>();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 16 * 1024];
        while let Ok(n) = out.read(&mut chunk) {
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            while let Some(pos) = buf.iter().position(|b| *b == 0) {
                let item: Vec<u8> = buf.drain(..=pos).collect();
                let s = String::from_utf8_lossy(&item[..item.len() - 1]).into_owned();
                if !s.is_empty() && tx.send(PathBuf::from(s)).is_err() {
                    return;
                }
            }
        }
    });

    let now = SystemTime::now();
    let content = q.content.as_deref().and_then(content_matcher);
    let mut srch = searcher();
    let mut buf = Vec::new();
    let mut sent = 0usize;
    let mut scanned = 0usize;
    let mut last = Instant::now();
    let mut capped = false;
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            break;
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(path) => {
                scanned += 1;
                if !q.include_ignored && is_noise(&path, opts.show_hidden) {
                    continue;
                }
                let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else { continue };
                let Ok(mut entry) = Entry::read(parent, name) else { continue };
                let Ok(rel) = path.strip_prefix("/") else { continue };
                entry.name = rel.to_string_lossy().as_ref().into();
                if !filter::matches(q, &entry, now) || !filter::has_tags(q, &path) {
                    continue;
                }
                let mut matches = Vec::new();
                if let (Some(m), EntryKind::File) = (&content, entry.kind) {
                    if entry.size <= MAX_CONTENT_BYTES {
                        matches = content_matches(&mut srch, m, &path);
                    }
                }
                let location = tilde(parent);
                buf.push(Hit { path, entry, location, matches });
                if sent + buf.len() >= MAX_RESULTS {
                    capped = true;
                    let _ = child.kill();
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if buf.len() >= 256 || (!buf.is_empty() && last.elapsed() >= Duration::from_millis(100)) {
            sent += buf.len();
            sink(SearchEvent::Hits(std::mem::take(&mut buf)));
            sink(SearchEvent::Progress { scanned });
            last = Instant::now();
        }
    }
    if !buf.is_empty() && !cancel.load(Ordering::Relaxed) {
        sent += buf.len();
        sink(SearchEvent::Hits(buf));
    }
    let _ = child.wait();
    let _ = reader.join();
    sink(SearchEvent::Done(Summary { total: sent, elapsed: started.elapsed(), unreadable: 0, capped }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_queries() {
        assert_eq!(mdfind_query(&Query::parse("size:huge")), None);
        assert_eq!(mdfind_query(&Query::parse("pir")).unwrap(), r#"kMDItemFSName == "*pir*"cd"#);
        assert_eq!(mdfind_query(&Query::parse("*.dts")).unwrap(), r#"kMDItemFSName == "*.dts"cd"#);
        let q = mdfind_query(&Query::parse(r#"content:"say \"hi\"" kind:image ext:png,jpg"#)).unwrap();
        assert!(q.contains(r#"kMDItemTextContent == "say \"hi\""cdw"#), "{q}");
        assert!(q.contains(r#"(kMDItemContentTypeTree == "public.image")"#));
        assert!(q.contains(r#"(kMDItemFSName == "*.png"c || kMDItemFSName == "*.jpg"c)"#));
        assert_eq!(q.matches(" && ").count(), 2);
        assert_eq!(mdfind_query(&Query::parse("tag:Red")).unwrap(), r#"kMDItemUserTags == "Red"cd"#);
    }

    /// Needs Spotlight enabled. `cargo test -p zen-search -- --ignored`
    #[test]
    #[ignore]
    fn spotlight_finds_apps_and_hides_system_noise() {
        let run = |q: &str| {
            let mut hits = Vec::new();
            search_spotlight(&Query::parse(q), crate::SearchOpts::default(), &AtomicBool::new(false), |ev| {
                if let SearchEvent::Hits(h) = ev {
                    hits.extend(h);
                }
            });
            hits
        };
        let hits = run("safari");
        assert!(!hits.is_empty(), "Spotlight returned nothing");
        assert!(hits.iter().all(|h| !h.path.starts_with("/System") && !h.path.starts_with("/Library")));
        let all = run("safari ignored:yes");
        assert!(all.len() > hits.len(), "ignored:yes includes system locations");
        assert!(all.iter().any(|h| h.path.starts_with("/System") || h.path.starts_with("/Library")));
    }

    #[test]
    fn noise_rules() {
        let home = zen_core::paths::home();
        assert!(is_noise(Path::new("/System/Library/x"), false));
        assert!(is_noise(&home.join("Library/Caches/x"), true));
        assert!(is_noise(&home.join("proj/.git/config"), false));
        assert!(!is_noise(&home.join("proj/.git/config"), true));
        assert!(!is_noise(&home.join("Documents/a.pdf"), false));
        assert!(!is_noise(Path::new("/Applications/Safari.app"), false));
    }
}
