use crate::exec::{move_path, remove_any, rename_all};
use crate::OpsError;
use std::path::PathBuf;

/// What a finished operation did, in enough detail to reverse it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UndoRecord {
    /// (original location, location inside the Trash)
    Trashed(Vec<(PathBuf, PathBuf)>),
    /// Items restored from the Trash; reversing trashes them again.
    Untrashed(Vec<PathBuf>),
    /// (from, to)
    Moved(Vec<(PathBuf, PathBuf)>),
    /// Newly created copies.
    Copied(Vec<PathBuf>),
    Renamed { from: PathBuf, to: PathBuf },
    Created(PathBuf),
    /// (from, to) of a batch rename.
    RenamedMany(Vec<(PathBuf, PathBuf)>),
}

impl UndoRecord {
    /// Menu/tooltip label, e.g. "Undo Rename".
    pub fn verb(&self) -> &'static str {
        match self {
            UndoRecord::Trashed(_) => "Delete",
            UndoRecord::Untrashed(_) => "Restore",
            UndoRecord::Moved(_) => "Move",
            UndoRecord::Copied(_) => "Copy",
            UndoRecord::Renamed { .. } | UndoRecord::RenamedMany(_) => "Rename",
            UndoRecord::Created(_) => "New",
        }
    }
}

/// Reverses `rec`, returning a record that reverses the reversal (for redo).
/// Blocking: call from a background thread.
pub fn reverse(rec: &UndoRecord) -> Result<UndoRecord, OpsError> {
    Ok(match rec {
        UndoRecord::Trashed(pairs) => {
            let mut restored = Vec::new();
            for (orig, loc) in pairs {
                if let Some(parent) = orig.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                move_path(loc, orig)?;
                restored.push(orig.clone());
            }
            UndoRecord::Untrashed(restored)
        }
        UndoRecord::Untrashed(paths) | UndoRecord::Copied(paths) => trash_all(paths)?,
        UndoRecord::Created(p) => trash_all(std::slice::from_ref(p))?,
        UndoRecord::Moved(pairs) => {
            let mut back = Vec::new();
            for (from, to) in pairs.iter().rev() {
                move_path(to, from)?;
                back.push((to.clone(), from.clone()));
            }
            UndoRecord::Moved(back)
        }
        UndoRecord::Renamed { from, to } => {
            std::fs::rename(to, from)?;
            UndoRecord::Renamed { from: to.clone(), to: from.clone() }
        }
        UndoRecord::RenamedMany(pairs) => {
            let back: Vec<_> = pairs.iter().map(|(from, to)| (to.clone(), from.clone())).collect();
            rename_all(&back)?;
            UndoRecord::RenamedMany(back)
        }
    })
}

fn trash_all(paths: &[PathBuf]) -> Result<UndoRecord, OpsError> {
    let mut pairs = Vec::new();
    for p in paths {
        match zen_mac::trash(p) {
            Ok(loc) => pairs.push((p.clone(), loc)),
            // Fall back to deletion only for items that can't be trashed (e.g. some volumes).
            Err(e) if pairs.is_empty() && paths.len() == 1 => {
                remove_any(p).map_err(|_| e)?;
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(UndoRecord::Trashed(pairs))
}

/// Undo/redo stacks. Executing a record is up to the caller (see [`reverse`]).
#[derive(Debug, Default)]
pub struct UndoJournal {
    undo: Vec<UndoRecord>,
    redo: Vec<UndoRecord>,
}

impl UndoJournal {
    const LIMIT: usize = 100;

    /// Records a fresh user operation; clears redo.
    pub fn push(&mut self, rec: UndoRecord) {
        self.redo.clear();
        self.undo.push(rec);
        if self.undo.len() > Self::LIMIT {
            self.undo.remove(0);
        }
    }
    pub fn take_undo(&mut self) -> Option<UndoRecord> {
        self.undo.pop()
    }
    pub fn take_redo(&mut self) -> Option<UndoRecord> {
        self.redo.pop()
    }
    /// After successfully reversing an undo record, store its inverse for redo.
    pub fn undone(&mut self, inverse: UndoRecord) {
        self.redo.push(inverse);
    }
    /// After successfully redoing, store the inverse back on the undo stack (keeps redo stack).
    pub fn redone(&mut self, inverse: UndoRecord) {
        self.undo.push(inverse);
    }
    pub fn peek_undo(&self) -> Option<&UndoRecord> {
        self.undo.last()
    }
    pub fn peek_redo(&self) -> Option<&UndoRecord> {
        self.redo.last()
    }
}
