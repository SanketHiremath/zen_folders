//! Watches one folder (non-recursively) via FSEvents and reports debounced, per-entry diffs.
#![forbid(unsafe_code)]

use compact_str::CompactString;
use crossbeam_channel::{RecvTimeoutError, Sender};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use zen_core::Entry;

/// Quiet period before a batch is flushed.
const DEBOUNCE: Duration = Duration::from_millis(50);
/// Upper bound on how long a busy folder can delay a flush.
const MAX_DELAY: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq)]
pub enum Diff {
    /// Entry was added or changed.
    Upsert(Entry),
    /// Entry with this name no longer exists.
    Removed(CompactString),
    /// Events were dropped or coalesced; re-list the folder.
    Rescan,
    /// The watched folder itself was deleted or unmounted.
    Gone,
}

/// Keeps the watch alive; dropping it stops watching.
pub struct WatchHandle {
    _watcher: RecommendedWatcher,
}

enum Raw {
    Paths(Vec<PathBuf>),
    Rescan,
}

/// Starts watching `dir`. `sink` is called from a background thread with each batch.
pub fn watch(
    dir: &Path,
    sink: impl Fn(Vec<Diff>) + Send + 'static,
) -> Result<WatchHandle, notify::Error> {
    let shown = dir.to_path_buf();
    let canon = dir.canonicalize().unwrap_or_else(|_| shown.clone());
    let (tx, rx) = crossbeam_channel::unbounded::<Raw>();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
        forward(&tx, res);
    })?;
    watcher.watch(dir, RecursiveMode::NonRecursive)?;

    std::thread::Builder::new()
        .name("zen-watch".into())
        .spawn(move || {
            while let Ok(first) = rx.recv() {
                let mut names = BTreeSet::new();
                let mut rescan = false;
                let mut gone = false;
                let started = Instant::now();
                let mut absorb = |raw: Raw| match raw {
                    Raw::Rescan => rescan = true,
                    Raw::Paths(ps) => {
                        for p in ps {
                            if p == canon || p == shown {
                                if !shown.exists() {
                                    gone = true;
                                }
                            } else if p.parent() == Some(&canon) || p.parent() == Some(&shown) {
                                if let Some(n) = p.file_name().and_then(|n| n.to_str()) {
                                    names.insert(n.to_string());
                                }
                            }
                        }
                    }
                };
                absorb(first);
                loop {
                    let left = MAX_DELAY.saturating_sub(started.elapsed()).min(DEBOUNCE);
                    if left.is_zero() {
                        break;
                    }
                    match rx.recv_timeout(left) {
                        Ok(raw) => absorb(raw),
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                let batch = if gone {
                    vec![Diff::Gone]
                } else if rescan {
                    vec![Diff::Rescan]
                } else {
                    names
                        .into_iter()
                        .map(|n| match Entry::read(&shown, &n) {
                            Ok(e) => Diff::Upsert(e),
                            Err(_) => Diff::Removed(CompactString::from(n)),
                        })
                        .collect()
                };
                if !batch.is_empty() {
                    sink(batch);
                }
            }
        })
        .map_err(notify::Error::io)?;
    Ok(WatchHandle { _watcher: watcher })
}

fn forward(tx: &Sender<Raw>, res: notify::Result<Event>) {
    match res {
        Ok(ev) if ev.need_rescan() => {
            let _ = tx.send(Raw::Rescan);
        }
        Ok(ev) => {
            let _ = tx.send(Raw::Paths(ev.paths));
        }
        Err(_) => {
            let _ = tx.send(Raw::Rescan);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn collect_until(
        log: &Arc<Mutex<Vec<Diff>>>,
        pred: impl Fn(&[Diff]) -> bool,
    ) -> Vec<Diff> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            {
                let l = log.lock().unwrap();
                if pred(&l) {
                    return l.clone();
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        log.lock().unwrap().clone()
    }

    #[test]
    fn reports_add_and_remove() {
        let t = tempfile::tempdir().unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let l2 = log.clone();
        let _h = watch(t.path(), move |b| l2.lock().unwrap().extend(b)).unwrap();
        std::thread::sleep(Duration::from_millis(300)); // FSEvents stream start-up

        std::fs::write(t.path().join("new.txt"), b"hi").unwrap();
        let got = collect_until(&log, |l| {
            l.iter().any(|d| matches!(d, Diff::Upsert(e) if e.name == "new.txt"))
        });
        assert!(got.iter().any(|d| matches!(d, Diff::Upsert(e) if e.name == "new.txt")), "{got:?}");

        std::fs::remove_file(t.path().join("new.txt")).unwrap();
        let got = collect_until(&log, |l| {
            l.iter().any(|d| matches!(d, Diff::Removed(n) if n == "new.txt"))
        });
        assert!(got.iter().any(|d| matches!(d, Diff::Removed(n) if n == "new.txt")), "{got:?}");
    }
}
