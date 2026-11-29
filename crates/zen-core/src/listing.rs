use crate::Entry;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, thiserror::Error)]
pub enum ListError {
    #[error("access denied: {0}")]
    PermissionDenied(PathBuf),
    #[error("folder not found: {0}")]
    NotFound(PathBuf),
    #[error("not a folder: {0}")]
    NotADirectory(PathBuf),
    #[error("cannot read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl ListError {
    fn from_io(path: &Path, e: std::io::Error) -> Self {
        use std::io::ErrorKind::*;
        match e.kind() {
            PermissionDenied => Self::PermissionDenied(path.into()),
            NotFound => Self::NotFound(path.into()),
            NotADirectory => Self::NotADirectory(path.into()),
            _ => Self::Io { path: path.into(), source: e },
        }
    }
}

/// Lists `dir`, delivering entries to `sink` in chunks of up to `chunk_size`.
///
/// Entries that vanish or cannot be stat'ed mid-listing are skipped. Listing stops early (without
/// error) when `cancel` becomes true. Intended to run on a background thread.
pub fn list_dir(
    dir: &Path,
    chunk_size: usize,
    cancel: &AtomicBool,
    mut sink: impl FnMut(Vec<Entry>),
) -> Result<(), ListError> {
    let chunk_size = chunk_size.max(1);
    let rd = std::fs::read_dir(dir).map_err(|e| ListError::from_io(dir, e))?;
    let mut buf = Vec::with_capacity(chunk_size);
    for item in rd {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let Ok(item) = item else { continue };
        let name = item.file_name();
        let Some(name) = name.to_str() else { continue };
        if let Ok(entry) = Entry::read(dir, name) {
            buf.push(entry);
        }
        if buf.len() == chunk_size {
            sink(std::mem::replace(&mut buf, Vec::with_capacity(chunk_size)));
        }
    }
    if !buf.is_empty() {
        sink(buf);
    }
    Ok(())
}

/// Convenience: collect a full listing.
pub fn list_all(dir: &Path) -> Result<Vec<Entry>, ListError> {
    let mut out = Vec::new();
    list_dir(dir, 1024, &AtomicBool::new(false), |c| out.extend(c))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn chunks_and_counts() {
        let t = tempfile::tempdir().unwrap();
        for i in 0..1050 {
            fs::write(t.path().join(format!("f{i}")), b"").unwrap();
        }
        let mut chunks = vec![];
        list_dir(t.path(), 500, &AtomicBool::new(false), |c| chunks.push(c.len())).unwrap();
        assert_eq!(chunks, vec![500, 500, 50]);
    }

    #[test]
    fn cancel_stops_early() {
        let t = tempfile::tempdir().unwrap();
        for i in 0..100 {
            fs::write(t.path().join(format!("f{i}")), b"").unwrap();
        }
        let cancel = AtomicBool::new(false);
        let mut seen = 0;
        list_dir(t.path(), 10, &cancel, |c| {
            seen += c.len();
            cancel.store(true, Ordering::Relaxed);
        })
        .unwrap();
        assert_eq!(seen, 10);
    }

    #[test]
    fn errors_are_classified() {
        let t = tempfile::tempdir().unwrap();
        let missing = t.path().join("nope");
        assert!(matches!(list_all(&missing), Err(ListError::NotFound(_))));
        let file = t.path().join("f");
        fs::write(&file, b"").unwrap();
        assert!(matches!(list_all(&file), Err(ListError::NotADirectory(_))));
    }
}
