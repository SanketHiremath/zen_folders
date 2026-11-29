use crate::{filter, Hit, Query, SearchEvent, SearchOpts, Summary, MAX_CONTENT_BYTES, MAX_MATCHES_PER_FILE, MAX_RESULTS};
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{sinks, BinaryDetection, Searcher, SearcherBuilder};
use ignore::{WalkBuilder, WalkState};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};
use zen_core::{Entry, EntryKind};

const CHUNK: usize = 256;
const FLUSH_EVERY: Duration = Duration::from_millis(100);
const LINE_CLIP: usize = 300;

pub(crate) fn content_matcher(text: &str) -> Option<RegexMatcher> {
    RegexMatcherBuilder::new().case_insensitive(true).fixed_strings(true).build(text).ok()
}

pub(crate) fn searcher() -> Searcher {
    SearcherBuilder::new().binary_detection(BinaryDetection::quit(0)).line_number(true).build()
}

/// Up to `MAX_MATCHES_PER_FILE` matching lines of `path`.
pub(crate) fn content_matches(searcher: &mut Searcher, matcher: &RegexMatcher, path: &Path) -> Vec<(u64, String)> {
    let mut out = Vec::new();
    let _ = searcher.search_path(
        matcher,
        path,
        sinks::UTF8(|line_no, line| {
            let line = line.trim_end_matches(['\n', '\r']);
            let clipped: String = line.chars().take(LINE_CLIP).collect();
            out.push((line_no, clipped));
            Ok(out.len() < MAX_MATCHES_PER_FILE)
        }),
    );
    out
}

/// Recursively searches `root`, streaming results to `sink` from the calling thread.
/// Blocks until finished or `cancel` is set.
pub fn search_folder(root: &Path, q: &Query, opts: SearchOpts, cancel: &AtomicBool, mut sink: impl FnMut(SearchEvent)) {
    let started = Instant::now();
    let all = q.include_ignored;
    let hidden_ok = all || opts.show_hidden;
    let now = SystemTime::now();
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(12);
    let walker = WalkBuilder::new(root)
        .hidden(!hidden_ok)
        .git_ignore(!all)
        .git_exclude(!all)
        .ignore(!all)
        .git_global(false)
        .parents(true)
        .require_git(false)
        .follow_links(false)
        .threads(threads)
        .build_parallel();

    let scanned = AtomicUsize::new(0);
    let found = AtomicUsize::new(0);
    let unreadable = AtomicUsize::new(0);
    let capped = AtomicBool::new(false);
    let content = q.content.as_deref().and_then(content_matcher);
    let (tx, rx) = mpsc::channel::<Hit>();

    std::thread::scope(|s| {
        s.spawn(|| {
            walker.run(|| {
                let tx = tx.clone();
                let mut searcher = searcher();
                let (scanned, found, unreadable, capped, content) = (&scanned, &found, &unreadable, &capped, &content);
                Box::new(move |res| {
                    if cancel.load(Ordering::Relaxed) || capped.load(Ordering::Relaxed) {
                        return WalkState::Quit;
                    }
                    let dent = match res {
                        Ok(d) => d,
                        Err(_) => {
                            unreadable.fetch_add(1, Ordering::Relaxed);
                            return WalkState::Continue;
                        }
                    };
                    if dent.depth() == 0 {
                        return WalkState::Continue;
                    }
                    scanned.fetch_add(1, Ordering::Relaxed);
                    let path = dent.path();
                    let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
                        return WalkState::Continue;
                    };
                    let Ok(mut entry) = Entry::read(parent, name) else { return WalkState::Continue };
                    let Ok(rel) = path.strip_prefix(root) else { return WalkState::Continue };
                    entry.name = rel.to_string_lossy().as_ref().into();
                    if !filter::matches(q, &entry, now) || !filter::has_tags(q, path) {
                        return WalkState::Continue;
                    }
                    let mut matches = Vec::new();
                    if let Some(m) = content {
                        if entry.kind != EntryKind::File || (!all && entry.size > MAX_CONTENT_BYTES) {
                            return WalkState::Continue;
                        }
                        matches = content_matches(&mut searcher, m, path);
                        if matches.is_empty() {
                            return WalkState::Continue;
                        }
                    }
                    let location = rel.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                    if found.fetch_add(1, Ordering::Relaxed) + 1 >= MAX_RESULTS {
                        capped.store(true, Ordering::Relaxed);
                    }
                    let _ = tx.send(Hit { path: path.to_path_buf(), entry, location, matches });
                    WalkState::Continue
                })
            });
            drop(tx);
        });

        // Collector: batches hits and reports progress on the caller's thread.
        let mut buf = Vec::with_capacity(CHUNK);
        let mut last = Instant::now();
        let mut sent = 0usize;
        loop {
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(hit) => {
                    if sent + buf.len() < MAX_RESULTS {
                        buf.push(hit);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if buf.len() >= CHUNK || (!buf.is_empty() && last.elapsed() >= FLUSH_EVERY) {
                sent += buf.len();
                sink(SearchEvent::Hits(std::mem::replace(&mut buf, Vec::with_capacity(CHUNK))));
            }
            if last.elapsed() >= FLUSH_EVERY {
                last = Instant::now();
                sink(SearchEvent::Progress { scanned: scanned.load(Ordering::Relaxed) });
            }
        }
        if !buf.is_empty() && !cancel.load(Ordering::Relaxed) {
            sent += buf.len();
            sink(SearchEvent::Hits(buf));
        }
        sink(SearchEvent::Done(Summary {
            total: sent,
            elapsed: started.elapsed(),
            unreadable: unreadable.load(Ordering::Relaxed),
            capped: capped.load(Ordering::Relaxed),
        }));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tree() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        for (p, body) in [
            ("main/pir.c", "#include \"pir.h\"\nvoid pir_init(void) {\n  gpio_init(14);\n}\n"),
            ("main/pir.h", "void pir_init(void);\n"),
            ("main/camera.c", "void cam(void) { GPIO_INIT(2); }\n"),
            ("docs/readme.md", "Setup the PIR sensor\n"),
            ("build/pir.o", "ignored build output\n"),
            ("node_modules/x/pir.js", "nope\n"),
            (".hidden/pir.txt", "hidden\n"),
            ("other/CMakeLists.txt", "project(a)\n"),
            ("main/CMakeLists.txt", "idf_component_register()\n"),
        ] {
            let full = r.join(p);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(full, body).unwrap();
        }
        fs::write(r.join("blob.bin"), b"gpio_init\x00\x01\x02").unwrap();
        fs::write(r.join(".gitignore"), "build/\nnode_modules/\n").unwrap();
        t
    }

    fn run(root: &Path, q: &str, show_hidden: bool) -> (Vec<Hit>, Summary) {
        let mut hits = Vec::new();
        let mut summary = None;
        search_folder(root, &Query::parse(q), SearchOpts { show_hidden }, &AtomicBool::new(false), |ev| match ev {
            SearchEvent::Hits(h) => hits.extend(h),
            SearchEvent::Done(s) => summary = Some(s),
            _ => {}
        });
        hits.sort_by(|a, b| a.entry.name.cmp(&b.entry.name));
        (hits, summary.unwrap())
    }

    fn names(h: &[Hit]) -> Vec<&str> {
        h.iter().map(|h| h.entry.name.as_str()).collect()
    }

    #[test]
    fn names_respect_gitignore_and_hidden() {
        let t = tree();
        let (h, s) = run(t.path(), "pir", false);
        assert_eq!(names(&h), ["main/pir.c", "main/pir.h"]);
        assert_eq!(s.total, 2);
        assert_eq!(h[0].location, "main");
        assert_eq!(h[0].path, t.path().join("main/pir.c"));

        let (h, _) = run(t.path(), "pir", true);
        assert_eq!(names(&h), [".hidden/pir.txt", "main/pir.c", "main/pir.h"]);

        let (h, _) = run(t.path(), "pir ignored:yes", false);
        assert_eq!(names(&h), [".hidden/pir.txt", "build/pir.o", "main/pir.c", "main/pir.h", "node_modules/x/pir.js"]);
    }

    #[test]
    fn same_names_stay_distinct() {
        let t = tree();
        let (h, _) = run(t.path(), "cmakelists", false);
        assert_eq!(names(&h), ["main/CMakeLists.txt", "other/CMakeLists.txt"]);
    }

    #[test]
    fn content_search() {
        let t = tree();
        let (h, _) = run(t.path(), "content:gpio_init", false);
        assert_eq!(names(&h), ["main/camera.c", "main/pir.c"], "case-insensitive, binary skipped");
        let pir = &h[1];
        assert_eq!(pir.matches, vec![(3, "  gpio_init(14);".to_string())]);

        let (h, _) = run(t.path(), "content:pir ext:md", false);
        assert_eq!(names(&h), ["docs/readme.md"]);
        assert_eq!(h[0].matches[0].0, 1);
    }

    #[test]
    fn filters_and_folders() {
        let t = tree();
        let (h, _) = run(t.path(), "kind:folder", false);
        assert_eq!(names(&h), ["docs", "main", "other"]);
        let (h, _) = run(t.path(), "ext:h", false);
        assert_eq!(names(&h), ["main/pir.h"]);
        let tagged = t.path().join("main/camera.c");
        let hex = "62706c6973743030a101555265640a36080a0000000000000101000000000000000200000000000000000000000000000010";
        let ok = std::process::Command::new("/usr/bin/xattr").args(["-wx", zen_core::tags::XATTR, hex]).arg(&tagged).status().unwrap().success();
        assert!(ok);
        let (h, _) = run(t.path(), "tag:red", false);
        assert_eq!(names(&h), ["main/camera.c"]);
        let (h, _) = run(t.path(), "tag:red tag:blue", false);
        assert!(h.is_empty());
    }

    #[test]
    fn cancel_stops() {
        let t = tree();
        let cancel = AtomicBool::new(true);
        let mut n = 0;
        search_folder(t.path(), &Query::parse("p"), SearchOpts::default(), &cancel, |ev| {
            if let SearchEvent::Hits(h) = ev {
                n += h.len();
            }
        });
        assert_eq!(n, 0);
    }
}
