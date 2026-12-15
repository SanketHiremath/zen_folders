//! Quick Look thumbnails for the icon views: requested as tiles are drawn, generated a few at a
//! time in the background, and kept in a bounded cache.

use gpui::{App, Global, Image, ImageFormat};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use zen_core::{Entry, EntryKind};

/// Points on the longest side (rendered at 2x); covers the largest icon view.
const PT: f64 = 128.0;
/// Generations running at once. Each blocks a background thread.
const PARALLEL: usize = 4;
/// Thumbnails kept. More are kept while more than this are on screen.
const CACHED: usize = 400;
/// A thumbnail drawn this recently counts as on screen.
const ON_SCREEN: Duration = Duration::from_secs(5);
/// Requests beyond this drop the oldest, which have usually scrolled out of sight.
const QUEUED: usize = 200;

const EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "heic", "heif", "webp", "tif", "tiff", "bmp", "svg", "raw", "dng", "cr2", "cr3", "nef", "arw",
    "pdf", "mp4", "mov", "m4v", "avi", "mkv",
];

/// A changed file gets a new key, so its thumbnail is redone.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct Key {
    path: PathBuf,
    modified: Option<SystemTime>,
    size: u64,
}

impl Key {
    /// `None` for items that only ever show their file-type icon.
    pub fn for_entry(path: PathBuf, e: &Entry) -> Option<Self> {
        let wanted = e.kind == EntryKind::File && EXTENSIONS.iter().any(|x| e.ext.eq_ignore_ascii_case(x));
        wanted.then_some(Self { path, modified: e.modified, size: e.size })
    }
}

#[derive(Default)]
pub struct ThumbCache {
    /// Each thumbnail with when it was last drawn.
    ready: HashMap<Key, (Option<Arc<Image>>, Instant)>,
    queue: VecDeque<Key>,
    pending: HashSet<Key>,
    running: usize,
}

impl Global for ThumbCache {}

/// The thumbnail if it's ready; otherwise queues it and returns `None`.
pub fn thumbnail(key: Key, cx: &mut App) -> Option<Arc<Image>> {
    let cache = cx.default_global::<ThumbCache>();
    if let Some((img, drawn)) = cache.ready.get_mut(&key) {
        *drawn = Instant::now();
        return img.clone();
    }
    if cache.pending.insert(key.clone()) {
        cache.queue.push_back(key);
        if cache.queue.len() > QUEUED {
            if let Some(old) = cache.queue.pop_front() {
                cache.pending.remove(&old);
            }
        }
        pump(cx);
    }
    None
}

/// Cloud files that haven't been downloaded: reading one would download it.
fn online_only(path: &Path) -> bool {
    use std::os::macos::fs::MetadataExt;
    const SF_DATALESS: u32 = 0x4000_0000;
    std::fs::metadata(path).is_ok_and(|m| m.st_flags() & SF_DATALESS != 0)
}

/// Starts queued work, newest request first.
fn pump(cx: &mut App) {
    loop {
        let cache = cx.global_mut::<ThumbCache>();
        if cache.running >= PARALLEL {
            return;
        }
        let Some(key) = cache.queue.pop_back() else { return };
        cache.running += 1;
        let path = key.path.clone();
        let task = cx.background_executor().spawn(async move {
            if online_only(&path) {
                return None;
            }
            zen_mac::preview::thumbnail(&path, PT, 2.0, Duration::from_secs(5))
        });
        cx.spawn(async move |cx| {
            let png = task.await;
            let _ = cx.update(|cx| finish(key, png, cx));
        })
        .detach();
    }
}

fn finish(key: Key, png: Option<Vec<u8>>, cx: &mut App) {
    let image = png.map(|b| Arc::new(Image::from_bytes(ImageFormat::Png, b)));
    let cache = cx.global_mut::<ThumbCache>();
    cache.running -= 1;
    cache.pending.remove(&key);
    let now = Instant::now();
    cache.ready.insert(key, (image, now));
    let stale = stale_excess(cache.ready.iter().map(|(k, (_, drawn))| (k, *drawn)), CACHED, now, ON_SCREEN);
    let stale: Vec<Key> = stale.into_iter().cloned().collect();
    let evicted: Vec<Arc<Image>> = stale.iter().filter_map(|k| cache.ready.remove(k)).filter_map(|(img, _)| img).collect();
    for old in evicted {
        old.remove_asset(cx);
    }
    cx.refresh_windows();
    pump(cx);
}

/// The entries to drop to get back to `cap`: longest undrawn first. One drawn within `keep` is
/// never dropped, or a screen showing more than `cap` would regenerate thumbnails forever.
fn stale_excess<K>(entries: impl IntoIterator<Item = (K, Instant)>, cap: usize, now: Instant, keep: Duration) -> Vec<K> {
    let mut all: Vec<(K, Instant)> = entries.into_iter().collect();
    let excess = all.len().saturating_sub(cap);
    if excess == 0 {
        return Vec::new();
    }
    all.retain(|(_, drawn)| now.saturating_duration_since(*drawn) >= keep);
    all.sort_by_key(|(_, drawn)| *drawn);
    all.into_iter().take(excess).map(|(k, _)| k).collect()
}

#[cfg(test)]
mod tests {
    use super::stale_excess;
    use std::time::{Duration, Instant};

    #[test]
    fn evicts_the_longest_unused_but_never_one_still_on_screen() {
        let now = Instant::now() + Duration::from_secs(100);
        let ago = |s| now - Duration::from_secs(s);
        let keep = Duration::from_secs(5);
        let entries = [("new", ago(0)), ("old", ago(60)), ("older", ago(90)), ("drawn", ago(1))];
        assert_eq!(stale_excess(entries, 3, now, keep), ["older"]);
        assert_eq!(stale_excess(entries, 1, now, keep), ["older", "old"], "the two on screen stay");
        assert!(stale_excess(entries, 4, now, keep).is_empty());
    }
}
