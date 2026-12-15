//! File-operation engine: copy, move, trash, delete, rename, create — run on background threads
//! with progress reporting, conflict resolution, cancellation and undo records.
#![forbid(unsafe_code)]

mod exec;
pub mod undo;

use crossbeam_channel::{Receiver, Sender};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::SystemTime;

pub use undo::{reverse, UndoJournal, UndoRecord};

pub type JobId = u64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobKind {
    /// Copy `sources` into directory `dest`.
    Copy,
    /// Move `sources` into directory `dest`.
    Move,
    Trash,
    DeletePermanently,
    /// Rename the single source to `new_name` within its directory.
    Rename { new_name: String },
    /// Rename `sources[i]` to `names[i]` within its directory, all or nothing.
    RenameMany { names: Vec<String> },
    /// Create a folder named (uniquely) `name` in `dest`.
    NewFolder { name: String },
    /// Create an empty file named (uniquely) `name` in `dest`.
    NewFile { name: String },
    /// Zip `sources` into `dest/name` (made unique).
    Compress { name: String },
    /// Extract each source archive next to itself.
    Extract { here: bool },
    /// Move trashed `sources[i]` to `targets[i]` (computed by zen-trash).
    RestoreFromTrash { targets: Vec<PathBuf> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictPolicy {
    Ask,
    Replace,
    Skip,
    KeepBoth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictChoice {
    Replace,
    Skip,
    KeepBoth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConflictReply {
    pub choice: ConflictChoice,
    pub apply_to_all: bool,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub kind: JobKind,
    pub sources: Vec<PathBuf>,
    pub dest: Option<PathBuf>,
    pub policy: ConflictPolicy,
}

impl Job {
    pub fn new(kind: JobKind, sources: Vec<PathBuf>, dest: Option<PathBuf>) -> Self {
        Self { kind, sources, dest, policy: ConflictPolicy::Ask }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub items_done: u64,
    pub items_total: u64,
    pub current: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConflictRequest {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub src_size: u64,
    pub dst_size: u64,
    pub src_modified: Option<SystemTime>,
    pub dst_modified: Option<SystemTime>,
    pub is_dir: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub items_done: u64,
    pub failures: Vec<(PathBuf, String)>,
    pub cancelled: bool,
    /// Top-level destination paths produced by the job (for selecting after paste/create).
    pub outputs: Vec<PathBuf>,
    pub undo: Option<UndoRecord>,
}

#[derive(Clone, Debug)]
pub enum OpsEvent {
    Started { id: JobId, kind: JobKind },
    Progress { id: JobId, progress: Progress },
    Conflict { id: JobId, request: ConflictRequest },
    Finished { id: JobId, summary: Summary },
}

#[derive(Debug, thiserror::Error)]
pub enum OpsError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Mac(#[from] zen_mac::MacError),
    #[error("{}", zen_core::i18n::tr("cannot copy or move a folder into itself"))]
    IntoItself,
    #[error("{}", zen_core::i18n::trf("an item named \"{0}\" already exists", &[&.0]))]
    Exists(String),
    #[error("{}", zen_core::i18n::tr("invalid name"))]
    InvalidName,
    #[error("{}", zen_core::i18n::tr("job needs a destination folder"))]
    NoDestination,
    #[error("{}", zen_core::i18n::tr("cancelled"))]
    Cancelled,
}

/// Shared control block between the UI's [`JobHandle`] and the worker thread.
#[derive(Debug)]
pub(crate) struct Control {
    pub cancel: AtomicBool,
    pub paused: AtomicBool,
    pub replies: Receiver<ConflictReply>,
}

/// UI-side handle for controlling a running job.
#[derive(Clone, Debug)]
pub struct JobHandle {
    pub id: JobId,
    control: Arc<Control>,
    reply_tx: Sender<ConflictReply>,
}

impl JobHandle {
    pub fn cancel(&self) {
        self.control.cancel.store(true, Ordering::Relaxed);
    }
    pub fn set_paused(&self, paused: bool) {
        self.control.paused.store(paused, Ordering::Relaxed);
    }
    pub fn is_paused(&self) -> bool {
        self.control.paused.load(Ordering::Relaxed)
    }
    /// Answers an outstanding [`OpsEvent::Conflict`].
    pub fn resolve(&self, reply: ConflictReply) {
        let _ = self.reply_tx.send(reply);
    }
}

/// Spawns each submitted job on its own worker thread and reports through `events`.
pub struct OpsQueue {
    events: Sender<OpsEvent>,
    next_id: AtomicU64,
}

impl OpsQueue {
    pub fn new(events: Sender<OpsEvent>) -> Self {
        Self { events, next_id: AtomicU64::new(1) }
    }

    pub fn submit(&self, job: Job) -> JobHandle {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply_tx, replies) = crossbeam_channel::bounded(1);
        let control = Arc::new(Control {
            cancel: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            replies,
        });
        let events = self.events.clone();
        let ctl = control.clone();
        let _ = std::thread::Builder::new()
            .name(format!("zen-job-{id}"))
            .spawn(move || {
                let _ = events.send(OpsEvent::Started { id, kind: job.kind.clone() });
                let summary = exec::run(id, &job, &ctl, &events);
                let _ = events.send(OpsEvent::Finished { id, summary });
            });
        JobHandle { id, control, reply_tx }
    }
}

/// Runs a job synchronously on the current thread (used by tests and undo).
pub fn run_blocking(job: Job) -> (Summary, Vec<OpsEvent>) {
    let (tx, rx) = crossbeam_channel::unbounded();
    // Sender dropped immediately: an `Ask` conflict sees a disconnected channel and skips.
    let (_, replies) = crossbeam_channel::bounded(1);
    let ctl = Control { cancel: AtomicBool::new(false), paused: AtomicBool::new(false), replies };
    let summary = exec::run(0, &job, &ctl, &tx);
    drop(tx);
    (summary, rx.iter().collect())
}

#[cfg(test)]
mod tests;
