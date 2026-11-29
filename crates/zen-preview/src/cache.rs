use lru::LruCache;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A preview is reusable only while the file's size and mtime are unchanged.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct CacheKey {
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
    pub size: u64,
    /// Distinguishes e.g. preview vs details results for the same file.
    pub mode: u8,
}

impl CacheKey {
    pub fn new(path: &Path, modified: Option<SystemTime>, size: u64, mode: u8) -> Self {
        Self { path: path.to_path_buf(), modified, size, mode }
    }
}

pub struct PreviewCache<V> {
    inner: LruCache<CacheKey, V>,
}

impl<V: Clone> PreviewCache<V> {
    pub const CAPACITY: usize = 32;

    pub fn new() -> Self {
        Self::with_capacity(Self::CAPACITY)
    }

    pub fn with_capacity(n: usize) -> Self {
        Self { inner: LruCache::new(NonZeroUsize::new(n.max(1)).unwrap_or(NonZeroUsize::MIN)) }
    }

    pub fn get(&mut self, k: &CacheKey) -> Option<V> {
        self.inner.get(k).cloned()
    }

    pub fn put(&mut self, k: CacheKey, v: V) {
        self.inner.put(k, v);
    }

    pub fn len(&self) -> usize {
        self.inner.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }
}

impl<V: Clone> Default for PreviewCache<V> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_and_keys_on_mtime() {
        let mut c = PreviewCache::with_capacity(2);
        let t0 = SystemTime::UNIX_EPOCH;
        let a = CacheKey::new(Path::new("/a"), Some(t0), 1, 0);
        c.put(a.clone(), 1);
        c.put(CacheKey::new(Path::new("/b"), Some(t0), 1, 0), 2);
        assert_eq!(c.get(&a), Some(1)); // touch a
        c.put(CacheKey::new(Path::new("/c"), Some(t0), 1, 0), 3); // evicts b
        assert_eq!(c.len(), 2);
        assert!(c.get(&CacheKey::new(Path::new("/b"), Some(t0), 1, 0)).is_none());
        // Same path, new mtime → miss.
        let a2 = CacheKey::new(Path::new("/a"), Some(t0 + std::time::Duration::from_secs(1)), 1, 0);
        assert!(c.get(&a2).is_none());
    }
}
