use std::path::{Path, PathBuf};

/// Per-tab back/forward navigation history.
#[derive(Clone, Debug)]
pub struct History {
    back: Vec<PathBuf>,
    current: PathBuf,
    forward: Vec<PathBuf>,
}

impl History {
    pub fn new(start: PathBuf) -> Self {
        Self { back: Vec::new(), current: start, forward: Vec::new() }
    }

    pub fn current(&self) -> &Path {
        &self.current
    }

    /// Navigate to a new location; clears forward history. No-op if already there.
    pub fn push(&mut self, path: PathBuf) {
        if path == self.current {
            return;
        }
        let prev = std::mem::replace(&mut self.current, path);
        self.back.push(prev);
        self.forward.clear();
    }

    /// Replace current location without recording history (e.g. device removed).
    pub fn replace(&mut self, path: PathBuf) {
        self.current = path;
    }

    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn back(&mut self) -> Option<&Path> {
        let p = self.back.pop()?;
        let cur = std::mem::replace(&mut self.current, p);
        self.forward.push(cur);
        Some(&self.current)
    }

    pub fn forward(&mut self) -> Option<&Path> {
        let p = self.forward.pop()?;
        let cur = std::mem::replace(&mut self.current, p);
        self.back.push(cur);
        Some(&self.current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_forward() {
        let mut h = History::new("/a".into());
        assert!(!h.can_back());
        h.push("/b".into());
        h.push("/c".into());
        assert_eq!(h.back().unwrap(), Path::new("/b"));
        assert_eq!(h.back().unwrap(), Path::new("/a"));
        assert!(h.back().is_none());
        assert_eq!(h.forward().unwrap(), Path::new("/b"));
        h.push("/d".into());
        assert!(!h.can_forward());
        assert_eq!(h.current(), Path::new("/d"));
        h.push("/d".into());
        assert_eq!(h.back().unwrap(), Path::new("/b"));
    }
}
