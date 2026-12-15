//! The Trash as a Recycle Bin: lists `~/.Trash` and mounted volumes' `.Trashes/<uid>` with each
//! item's original location (from Finder's Put Back records) and deletion time.
#![forbid(unsafe_code)]

pub mod ds_store;

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, thiserror::Error)]
pub enum TrashError {
    #[error("{}", zen_core::i18n::tr("Zen needs Full Disk Access to show the Trash"))]
    PermissionDenied,
    #[error("{}", zen_core::i18n::trf("The original location of \"{0}\" is unknown", &[&.0]))]
    NoOriginal(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// One trash folder and the volume root its Put Back paths are relative to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrashRoot {
    pub dir: PathBuf,
    pub volume_root: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrashRoots(pub Vec<TrashRoot>);

impl TrashRoots {
    /// `~/.Trash` plus `/Volumes/*/.Trashes/<uid>` that exist.
    pub fn system() -> Self {
        let home = zen_core::paths::home();
        let mut roots = vec![TrashRoot { dir: home.join(".Trash"), volume_root: PathBuf::from("/") }];
        let uid = std::fs::metadata(&home).map(|m| m.uid()).unwrap_or(501);
        if let Ok(rd) = std::fs::read_dir("/Volumes") {
            for v in rd.flatten() {
                let vol = v.path();
                let dir = vol.join(".Trashes").join(uid.to_string());
                // The boot volume's alias in /Volumes points back at "/"; skip it.
                let is_boot = std::fs::canonicalize(&vol).map(|c| c == Path::new("/")).unwrap_or(false);
                if !is_boot && dir.is_dir() {
                    roots.push(TrashRoot { dir, volume_root: vol });
                }
            }
        }
        TrashRoots(roots)
    }

    /// Custom roots (tests, `ZEN_TRASH_DIRS`); Put Back paths resolve against `/`.
    pub fn custom(dirs: Vec<PathBuf>) -> Self {
        TrashRoots(dirs.into_iter().map(|dir| TrashRoot { dir, volume_root: PathBuf::from("/") }).collect())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrashItem {
    pub path: PathBuf,
    pub original: Option<PathBuf>,
    pub deleted: SystemTime,
    pub size: u64,
    pub is_dir: bool,
}

fn tree_size(p: &Path) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(p) else { return 0 };
    if !m.is_dir() {
        return m.len();
    }
    std::fs::read_dir(p).map(|rd| rd.flatten().map(|e| tree_size(&e.path())).sum()).unwrap_or(0)
}

/// Lists every item in the Trash. Fails with `PermissionDenied` only if the *first* root (the
/// home Trash) can't be read; unreadable volume trashes are skipped.
pub fn list(roots: &TrashRoots) -> Result<Vec<TrashItem>, TrashError> {
    let mut out = Vec::new();
    for (i, root) in roots.0.iter().enumerate() {
        let rd = match std::fs::read_dir(&root.dir) {
            Ok(rd) => rd,
            Err(e) if i == 0 && e.kind() == std::io::ErrorKind::PermissionDenied => return Err(TrashError::PermissionDenied),
            Err(e) if i == 0 && e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) if i == 0 => return Err(e.into()),
            Err(_) => continue,
        };
        let put_back = ds_store::read_put_back(&root.dir.join(".DS_Store"));
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name == ".DS_Store" || name == ".localized" {
                continue;
            }
            let path = e.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            let original = put_back.get(&name).filter(|pb| !pb.folder.is_empty()).map(|pb| {
                root.volume_root.join(pb.folder.trim_start_matches('/')).join(pb.name.as_deref().unwrap_or(&name))
            });
            // ctime changes when the item is renamed into the Trash: the deletion time.
            let deleted = UNIX_EPOCH + Duration::new(meta.ctime().max(0) as u64, meta.ctime_nsec().clamp(0, 999_999_999) as u32);
            out.push(TrashItem { size: tree_size(&path), is_dir: meta.is_dir(), path, original, deleted });
        }
    }
    out.sort_by_key(|i| std::cmp::Reverse(i.deleted));
    Ok(out)
}

/// Where `item` should go when restored: `dest_dir` if given, else its original location.
/// Name collisions get Explorer-style "name (2)".
pub fn restore_target(item: &TrashItem, dest_dir: Option<&Path>) -> Result<PathBuf, TrashError> {
    let name_of = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (dir, name) = match (dest_dir, &item.original) {
        (Some(d), Some(orig)) => (d.to_path_buf(), name_of(orig)),
        (Some(d), None) => (d.to_path_buf(), name_of(&item.path)),
        (None, Some(orig)) => (orig.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("/")), name_of(orig)),
        (None, None) => return Err(TrashError::NoOriginal(name_of(&item.path))),
    };
    std::fs::create_dir_all(&dir)?;
    Ok(zen_core::paths::unique_name(&dir, &name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fake_trash(t: &Path) -> (PathBuf, PathBuf) {
        let trash = t.join("Trash");
        let home = t.join("home/Documents");
        fs::create_dir_all(&trash).unwrap();
        fs::write(trash.join("report.pdf"), b"pdf").unwrap();
        fs::write(trash.join("photo 12.43.01.jpg"), b"jpg").unwrap();
        fs::create_dir_all(trash.join("folder/inner")).unwrap();
        fs::write(trash.join("folder/inner/x"), vec![0u8; 100]).unwrap();
        fs::write(trash.join("mystery.bin"), b"?").unwrap();
        let rel_docs = home.strip_prefix("/").unwrap().display().to_string() + "/";
        let rel_gone = t.join("missing/dir").strip_prefix("/").unwrap().display().to_string() + "/";
        let ds = ds_store::encode(&[
            ("report.pdf", "ptbL", &rel_docs),
            ("report.pdf", "ptbN", "report.pdf"),
            ("photo 12.43.01.jpg", "ptbL", &rel_docs),
            ("photo 12.43.01.jpg", "ptbN", "photo.jpg"),
            ("folder", "ptbL", &rel_gone),
        ]);
        fs::write(trash.join(".DS_Store"), ds).unwrap();
        (trash, home)
    }

    #[test]
    fn lists_with_original_locations() {
        let t = tempfile::tempdir().unwrap();
        let t = t.path().canonicalize().unwrap();
        let (trash, home) = fake_trash(&t);
        let items = list(&TrashRoots::custom(vec![trash.clone()])).unwrap();
        assert_eq!(items.len(), 4, "DS_Store itself is not listed");
        let by = |n: &str| items.iter().find(|i| i.path.file_name().unwrap() == n).unwrap().clone();
        assert_eq!(by("report.pdf").original, Some(home.join("report.pdf")));
        assert_eq!(by("photo 12.43.01.jpg").original, Some(home.join("photo.jpg")), "original name restored");
        assert_eq!(by("mystery.bin").original, None);
        let folder = by("folder");
        assert!(folder.is_dir);
        assert_eq!(folder.size, 100);
        assert_eq!(folder.original, Some(t.join("missing/dir/folder")));
    }

    #[test]
    fn restore_targets() {
        let t = tempfile::tempdir().unwrap();
        let t = t.path().canonicalize().unwrap();
        let (trash, home) = fake_trash(&t);
        let items = list(&TrashRoots::custom(vec![trash])).unwrap();
        let by = |n: &str| items.iter().find(|i| i.path.file_name().unwrap() == n).unwrap().clone();
        // Missing parent folders are recreated.
        let target = restore_target(&by("folder"), None).unwrap();
        assert_eq!(target, t.join("missing/dir/folder"));
        assert!(t.join("missing/dir").is_dir());
        // Conflict → keep both.
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("report.pdf"), b"new").unwrap();
        assert_eq!(restore_target(&by("report.pdf"), None).unwrap(), home.join("report (2).pdf"));
        // Unknown original needs a destination.
        assert!(matches!(restore_target(&by("mystery.bin"), None), Err(TrashError::NoOriginal(_))));
        assert_eq!(restore_target(&by("mystery.bin"), Some(&t)).unwrap(), t.join("mystery.bin"));
    }

    #[test]
    fn missing_home_trash_is_empty_and_system_roots_exist() {
        let t = tempfile::tempdir().unwrap();
        assert!(list(&TrashRoots::custom(vec![t.path().join("nope")])).unwrap().is_empty());
        assert!(TrashRoots::system().0[0].dir.ends_with(".Trash"));
    }
}
