use crate::{
    ConflictChoice, ConflictPolicy, ConflictRequest, Control, Job, JobId, JobKind, OpsError,
    OpsEvent, Progress, Summary, UndoRecord,
};
use crossbeam_channel::{RecvTimeoutError, Sender};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Error, ErrorKind, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use zen_core::paths::unique_name;

/// Files at least this large are copied in chunks across volumes (progress + cancel mid-file).
const CHUNKED_THRESHOLD: u64 = 4 * 1024 * 1024;
const CHUNK: usize = 1024 * 1024;
const EMIT_EVERY: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Copy,
    Move,
}

/// What happened to one top-level item.
enum Outcome {
    /// Destination did not exist before; it is entirely ours (undoable).
    New(PathBuf),
    /// Destination existed and was replaced or merged into (not undoable).
    Overwrote(PathBuf),
    Skipped,
}

pub(crate) struct Ctx<'a> {
    id: JobId,
    ctl: &'a Control,
    events: &'a Sender<OpsEvent>,
    policy: ConflictPolicy,
    progress: Progress,
    last_emit: Instant,
}

impl<'a> Ctx<'a> {
    fn check(&self) -> Result<(), OpsError> {
        while self.ctl.paused.load(Ordering::Relaxed) && !self.ctl.cancel.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
        }
        if self.ctl.cancel.load(Ordering::Relaxed) {
            Err(OpsError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn emit(&mut self, force: bool) {
        if force || self.last_emit.elapsed() >= EMIT_EVERY {
            self.last_emit = Instant::now();
            let _ = self
                .events
                .send(OpsEvent::Progress { id: self.id, progress: self.progress.clone() });
        }
    }

    fn add_bytes(&mut self, n: u64) {
        self.progress.bytes_done += n;
        self.emit(false);
    }

    fn item_done(&mut self, p: &Path) {
        self.progress.items_done += 1;
        self.progress.current = p.to_path_buf();
        self.emit(false);
    }

    fn resolve(&mut self, src: &Path, dst: &Path) -> Result<ConflictChoice, OpsError> {
        match self.policy {
            ConflictPolicy::Replace => return Ok(ConflictChoice::Replace),
            ConflictPolicy::Skip => return Ok(ConflictChoice::Skip),
            ConflictPolicy::KeepBoth => return Ok(ConflictChoice::KeepBoth),
            ConflictPolicy::Ask => {}
        }
        let sm = fs::symlink_metadata(src).ok();
        let dm = fs::symlink_metadata(dst).ok();
        let request = ConflictRequest {
            src: src.into(),
            dst: dst.into(),
            src_size: sm.as_ref().map_or(0, |m| m.len()),
            dst_size: dm.as_ref().map_or(0, |m| m.len()),
            src_modified: sm.as_ref().and_then(|m| m.modified().ok()),
            dst_modified: dm.as_ref().and_then(|m| m.modified().ok()),
            is_dir: sm.as_ref().is_some_and(|m| m.is_dir()),
        };
        let _ = self.events.send(OpsEvent::Conflict { id: self.id, request });
        loop {
            match self.ctl.replies.recv_timeout(Duration::from_millis(100)) {
                Ok(r) => {
                    if r.apply_to_all {
                        self.policy = match r.choice {
                            ConflictChoice::Replace => ConflictPolicy::Replace,
                            ConflictChoice::Skip => ConflictPolicy::Skip,
                            ConflictChoice::KeepBoth => ConflictPolicy::KeepBoth,
                        };
                    }
                    return Ok(r.choice);
                }
                Err(RecvTimeoutError::Timeout) => self.check()?,
                Err(RecvTimeoutError::Disconnected) => return Ok(ConflictChoice::Skip),
            }
        }
    }
}

pub(crate) fn run(id: JobId, job: &Job, ctl: &Control, events: &Sender<OpsEvent>) -> Summary {
    let mut ctx = Ctx {
        id,
        ctl,
        events,
        policy: job.policy,
        progress: Progress::default(),
        last_emit: Instant::now() - EMIT_EVERY,
    };
    let mut summary = Summary::default();
    match &job.kind {
        JobKind::Copy => transfer_all(&mut ctx, job, Mode::Copy, &mut summary),
        JobKind::Move => transfer_all(&mut ctx, job, Mode::Move, &mut summary),
        JobKind::Trash => trash_all(&mut ctx, job, &mut summary),
        JobKind::DeletePermanently => delete_all(&mut ctx, job, &mut summary),
        JobKind::Rename { new_name } => single(&mut summary, job, || rename(job, new_name)),
        JobKind::RenameMany { names } => match rename_many(job, names) {
            Ok(pairs) => {
                summary.outputs = pairs.iter().map(|(_, to)| to.clone()).collect();
                summary.undo = Some(UndoRecord::RenamedMany(pairs));
            }
            Err(e) => summary.failures.push((job.sources.first().cloned().unwrap_or_default(), e.to_string())),
        },
        JobKind::NewFolder { name } => single(&mut summary, job, || create(job, name, true)),
        JobKind::NewFile { name } => single(&mut summary, job, || create(job, name, false)),
        JobKind::Compress { name } => compress(&mut ctx, job, name, &mut summary),
        JobKind::Extract { here } => extract_all(&mut ctx, job, *here, &mut summary),
        JobKind::RestoreFromTrash { targets } => restore(&mut ctx, job, targets, &mut summary),
    }
    summary.items_done = ctx.progress.items_done.max(summary.outputs.len() as u64);
    ctx.emit(true);
    summary
}

fn single(
    summary: &mut Summary,
    job: &Job,
    f: impl FnOnce() -> Result<(PathBuf, UndoRecord), OpsError>,
) {
    match f() {
        Ok((out, undo)) => {
            summary.outputs.push(out);
            summary.undo = Some(undo);
        }
        Err(e) => {
            let p = job.sources.first().or(job.dest.as_ref()).cloned().unwrap_or_default();
            summary.failures.push((p, e.to_string()));
        }
    }
}

pub(crate) fn validate_name(name: &str) -> Result<(), OpsError> {
    let n = name.trim();
    if n.is_empty() || n == "." || n == ".." || n.contains('/') || n.contains('\0') {
        Err(OpsError::InvalidName)
    } else {
        Ok(())
    }
}

fn rename(job: &Job, new_name: &str) -> Result<(PathBuf, UndoRecord), OpsError> {
    validate_name(new_name)?;
    let src = job.sources.first().ok_or(OpsError::InvalidName)?;
    let parent = src.parent().ok_or(OpsError::InvalidName)?;
    let dst = parent.join(new_name.trim());
    if dst == *src {
        return Ok((dst.clone(), UndoRecord::Renamed { from: src.clone(), to: dst }));
    }
    if fs::symlink_metadata(&dst).is_ok() && !same_file(src, &dst) {
        return Err(OpsError::Exists(new_name.into()));
    }
    fs::rename(src, &dst)?;
    Ok((dst.clone(), UndoRecord::Renamed { from: src.clone(), to: dst }))
}

/// Returns the `(from, to)` pairs actually renamed.
fn rename_many(job: &Job, names: &[String]) -> Result<Vec<(PathBuf, PathBuf)>, OpsError> {
    if names.len() != job.sources.len() {
        return Err(OpsError::InvalidName);
    }
    let mut pairs = Vec::new();
    for (src, name) in job.sources.iter().zip(names) {
        // An item whose name isn't changing is left exactly as it is, spaces and all.
        if src.file_name().is_some_and(|n| n.to_string_lossy() == *name) {
            continue;
        }
        validate_name(name)?;
        let dst = src.parent().ok_or(OpsError::InvalidName)?.join(name.trim());
        if dst != *src {
            pairs.push((src.clone(), dst));
        }
    }
    rename_all(&pairs)?;
    Ok(pairs)
}

/// Renames every `from` to its `to`, or nothing. Goes through temporary names so that items can
/// swap names and change only letter case.
pub(crate) fn rename_all(pairs: &[(PathBuf, PathBuf)]) -> Result<(), OpsError> {
    let lower = |p: &Path| p.to_string_lossy().to_lowercase();
    let mut targets = HashSet::new();
    for (from, to) in pairs {
        let name = || to.file_name().unwrap_or_default().to_string_lossy().into_owned();
        // A folder and something inside it can't both be renamed in one pass.
        if pairs.iter().any(|(other, _)| other != from && from.starts_with(other)) {
            return Err(OpsError::InvalidName);
        }
        // An existing target is free only if it is one of the items being moved. Matching a
        // source's name ignoring case isn't enough: a case-sensitive disk can hold both.
        let occupied = fs::symlink_metadata(to).is_ok() && !pairs.iter().any(|(source, _)| same_file(source, to));
        if occupied || !targets.insert(lower(to)) {
            return Err(OpsError::Exists(name()));
        }
    }
    let temps: Vec<PathBuf> = pairs.iter().map(|(from, _)| unused_temp_name(from)).collect();
    let mut done: Vec<(&Path, &Path)> = Vec::new();
    let first = pairs.iter().zip(&temps).map(|((from, _), tmp)| (from.as_path(), tmp.as_path()));
    let second = pairs.iter().zip(&temps).map(|((_, to), tmp)| (tmp.as_path(), to.as_path()));
    for (a, b) in first.chain(second) {
        if let Err(e) = fs::rename(a, b) {
            for (a, b) in done.into_iter().rev() {
                let _ = fs::rename(b, a);
            }
            return Err(e.into());
        }
        done.push((a, b));
    }
    Ok(())
}

/// A temporary name next to `path` that nothing else is using. Numbered across the whole process,
/// so renames running at the same time never pick the same one.
fn unused_temp_name(path: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = path.with_file_name(format!(".zen-rename-{}-{n}", std::process::id()));
        if fs::symlink_metadata(&temp).is_err() {
            return temp;
        }
    }
}

fn create(job: &Job, name: &str, dir: bool) -> Result<(PathBuf, UndoRecord), OpsError> {
    validate_name(name)?;
    let dest = job.dest.as_ref().ok_or(OpsError::NoDestination)?;
    let p = unique_name(dest, name.trim());
    if dir {
        fs::create_dir(&p)?;
    } else {
        File::create_new(&p)?;
    }
    Ok((p.clone(), UndoRecord::Created(p)))
}

/// Progress callback for the archive engine: counts bytes and honours pause.
fn archive_progress<'c, 'a>(ctx: &'c mut Ctx<'a>) -> impl FnMut(u64) + use<'c, 'a> {
    move |n| {
        while ctx.ctl.paused.load(Ordering::Relaxed) && !ctx.ctl.cancel.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
        }
        ctx.add_bytes(n);
    }
}

fn compress(ctx: &mut Ctx, job: &Job, name: &str, summary: &mut Summary) {
    let Some(dest) = job.dest.as_deref().or_else(|| job.sources.first().and_then(|s| s.parent())) else {
        summary.failures.push((PathBuf::new(), OpsError::NoDestination.to_string()));
        return;
    };
    let target = unique_name(dest, name);
    for s in &job.sources {
        let (b, i) = tree_size(s);
        ctx.progress.bytes_total += b;
        ctx.progress.items_total += i;
    }
    ctx.progress.current = target.clone();
    ctx.emit(true);
    let ctl = ctx.ctl;
    let cancel = &ctl.cancel;
    let res = {
        let mut cb = archive_progress(ctx);
        zen_archive::compress_zip(&job.sources, &target, &mut cb, cancel)
    };
    match res {
        Ok(()) => {
            ctx.progress.items_done = ctx.progress.items_total;
            summary.outputs.push(target.clone());
            summary.undo = Some(UndoRecord::Created(target));
        }
        Err(zen_archive::ArchiveError::Cancelled) => summary.cancelled = true,
        Err(e) => summary.failures.push((target, e.to_string())),
    }
}

fn extract_all(ctx: &mut Ctx, job: &Job, here: bool, summary: &mut Summary) {
    let mode = if here { zen_archive::ExtractMode::Here } else { zen_archive::ExtractMode::IntoFolder };
    ctx.progress.items_total = job.sources.len() as u64;
    ctx.progress.bytes_total = job.sources.iter().map(|s| zen_archive::progress_total(s)).sum();
    ctx.emit(true);
    let mut created = Vec::new();
    for src in &job.sources {
        if ctx.check().is_err() {
            summary.cancelled = true;
            break;
        }
        ctx.progress.current = src.clone();
        let ctl = ctx.ctl;
        let cancel = &ctl.cancel;
        let res = {
            let mut cb = archive_progress(ctx);
            zen_archive::extract(src, mode, &mut cb, cancel)
        };
        match res {
            Ok(ex) => {
                for r in ex.rejected {
                    summary.failures.push((src.clone(), format!("Skipped unsafe path \"{r}\"")));
                }
                summary.outputs.extend(ex.outputs.iter().cloned());
                created.extend(ex.outputs);
            }
            Err(zen_archive::ArchiveError::Cancelled) => {
                summary.cancelled = true;
                break;
            }
            Err(e) => summary.failures.push((src.clone(), e.to_string())),
        }
        ctx.item_done(src);
    }
    if !created.is_empty() {
        summary.undo = Some(UndoRecord::Copied(created));
    }
}

fn restore(ctx: &mut Ctx, job: &Job, targets: &[PathBuf], summary: &mut Summary) {
    ctx.progress.items_total = job.sources.len() as u64;
    let mut restored = Vec::new();
    for (src, dst) in job.sources.iter().zip(targets) {
        if ctx.check().is_err() {
            summary.cancelled = true;
            break;
        }
        if let Some(p) = dst.parent() {
            let _ = fs::create_dir_all(p);
        }
        match move_path_ctx(ctx, src, dst) {
            Ok(()) => {
                summary.outputs.push(dst.clone());
                restored.push(dst.clone());
            }
            Err(e) => summary.failures.push((src.clone(), e.to_string())),
        }
        ctx.item_done(src);
    }
    if !restored.is_empty() {
        // Undo = put them back in the Trash.
        summary.undo = Some(UndoRecord::Untrashed(restored));
    }
}

fn trash_all(ctx: &mut Ctx, job: &Job, summary: &mut Summary) {
    ctx.progress.items_total = job.sources.len() as u64;
    let mut pairs = Vec::new();
    for src in &job.sources {
        if ctx.check().is_err() {
            summary.cancelled = true;
            break;
        }
        match zen_mac::trash(src) {
            Ok(loc) => pairs.push((src.clone(), loc)),
            Err(e) => summary.failures.push((src.clone(), e.to_string())),
        }
        ctx.item_done(src);
    }
    if !pairs.is_empty() {
        summary.undo = Some(UndoRecord::Trashed(pairs));
    }
}

fn delete_all(ctx: &mut Ctx, job: &Job, summary: &mut Summary) {
    ctx.progress.items_total = job.sources.len() as u64;
    for src in &job.sources {
        if ctx.check().is_err() {
            summary.cancelled = true;
            break;
        }
        if let Err(e) = remove_any(src) {
            summary.failures.push((src.clone(), e.to_string()));
        }
        ctx.item_done(src);
    }
}

fn transfer_all(ctx: &mut Ctx, job: &Job, mode: Mode, summary: &mut Summary) {
    let Some(dest) = job.dest.as_deref() else {
        for s in &job.sources {
            summary.failures.push((s.clone(), OpsError::NoDestination.to_string()));
        }
        return;
    };
    for s in &job.sources {
        let (b, i) = tree_size(s);
        ctx.progress.bytes_total += b;
        ctx.progress.items_total += i;
    }
    ctx.emit(true);

    let mut new_items: Vec<(PathBuf, PathBuf)> = Vec::new();
    for src in &job.sources {
        if ctx.check().is_err() {
            summary.cancelled = true;
            break;
        }
        let Some(name) = src.file_name() else { continue };
        if dest.starts_with(src) {
            summary.failures.push((src.clone(), OpsError::IntoItself.to_string()));
            continue;
        }
        let same_dir = src.parent() == Some(dest);
        if same_dir && mode == Mode::Move {
            continue; // moving onto itself is a no-op
        }
        let dst = if same_dir { unique_name(dest, &name.to_string_lossy()) } else { dest.join(name) };
        match transfer(ctx, src, &dst, mode) {
            Ok(Outcome::New(p)) => {
                summary.outputs.push(p.clone());
                new_items.push((src.clone(), p));
            }
            Ok(Outcome::Overwrote(p)) => summary.outputs.push(p),
            Ok(Outcome::Skipped) => {
                let (b, i) = tree_size(src);
                ctx.progress.bytes_done += b;
                ctx.progress.items_done += i;
            }
            Err(OpsError::Cancelled) => {
                summary.cancelled = true;
                break;
            }
            Err(e) => summary.failures.push((src.clone(), e.to_string())),
        }
    }
    if !new_items.is_empty() {
        summary.undo = Some(match mode {
            Mode::Copy => UndoRecord::Copied(new_items.into_iter().map(|(_, d)| d).collect()),
            Mode::Move => UndoRecord::Moved(new_items),
        });
    }
}

fn transfer(ctx: &mut Ctx, src: &Path, dst: &Path, mode: Mode) -> Result<Outcome, OpsError> {
    let mut dst = dst.to_path_buf();
    if fs::symlink_metadata(&dst).is_ok() {
        if same_file(src, &dst) {
            return Ok(Outcome::Skipped);
        }
        match ctx.resolve(src, &dst)? {
            ConflictChoice::Skip => return Ok(Outcome::Skipped),
            ConflictChoice::KeepBoth => {
                let parent = dst.parent().map(Path::to_path_buf).unwrap_or_default();
                let name = dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                dst = unique_name(&parent, &name);
            }
            ConflictChoice::Replace => {
                replace(ctx, src, &dst, mode)?;
                return Ok(Outcome::Overwrote(dst));
            }
        }
    }
    let result = match mode {
        Mode::Copy => copy_tree(ctx, src, &dst),
        Mode::Move => move_path_ctx(ctx, src, &dst),
    };
    match result {
        Ok(()) => Ok(Outcome::New(dst)),
        Err(e) => {
            // Never leave a half-written destination behind (the source is untouched).
            if mode == Mode::Copy || fs::symlink_metadata(src).is_ok() {
                let _ = remove_any(&dst);
            }
            Err(e)
        }
    }
}

/// Keep the existing destination until the incoming item is ready to take its place.
fn replace(ctx: &mut Ctx, src: &Path, dst: &Path, mode: Mode) -> Result<(), OpsError> {
    ctx.check()?;
    // A file and a directory cannot replace one another with an atomic rename.
    match (fs::symlink_metadata(src)?.is_dir(), fs::symlink_metadata(dst)?.is_dir()) {
        (true, true) => return merge_dir(ctx, src, dst, mode),
        (true, false) => return Err(Error::from(ErrorKind::NotADirectory).into()),
        (false, true) => return Err(Error::from(ErrorKind::IsADirectory).into()),
        (false, false) => {}
    }
    if mode == Mode::Move && try_rename(ctx, src, dst)? {
        return Ok(());
    }

    // Stage on the destination volume so the final rename is atomic. On error or
    // cancellation the temporary directory owns only the incomplete replacement.
    let staging = tempfile::tempdir_in(dst.parent().ok_or(OpsError::NoDestination)?)?;
    let incoming = staging.path().join("incoming");
    copy_tree(ctx, src, &incoming)?;
    ctx.check()?;
    fs::rename(&incoming, dst)?;
    if mode == Mode::Move {
        remove_any(src)?;
    }
    Ok(())
}

/// Folder conflict with "Replace": merge children into the existing folder, Explorer style.
fn merge_dir(ctx: &mut Ctx, src: &Path, dst: &Path, mode: Mode) -> Result<(), OpsError> {
    for child in fs::read_dir(src)? {
        ctx.check()?;
        let child = child?;
        let target = dst.join(child.file_name());
        match transfer(ctx, &child.path(), &target, mode)? {
            Outcome::Skipped => {
                let (b, i) = tree_size(&child.path());
                ctx.progress.bytes_done += b;
                ctx.progress.items_done += i;
            }
            Outcome::New(_) | Outcome::Overwrote(_) => {}
        }
    }
    ctx.item_done(src);
    if mode == Mode::Move {
        let _ = fs::remove_dir(src); // only succeeds if every child moved
    }
    Ok(())
}

fn move_path_ctx(ctx: &mut Ctx, src: &Path, dst: &Path) -> Result<(), OpsError> {
    if !try_rename(ctx, src, dst)? {
        copy_tree(ctx, src, dst)?;
        remove_any(src)?;
    }
    Ok(())
}

/// Returns false only when the move needs a cross-volume copy.
fn try_rename(ctx: &mut Ctx, src: &Path, dst: &Path) -> Result<bool, OpsError> {
    match fs::rename(src, dst) {
        Ok(()) => {
            let (b, i) = tree_size(dst);
            ctx.progress.bytes_done += b;
            ctx.progress.items_done += i;
            ctx.progress.current = dst.to_path_buf();
            ctx.emit(false);
            Ok(true)
        }
        Err(e) if e.raw_os_error() == Some(libc_exdev()) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// EXDEV ("cross-device link") on Darwin.
const fn libc_exdev() -> i32 {
    18
}

/// Moves a single path (rename, or copy+delete across volumes) without progress reporting.
pub(crate) fn move_path(src: &Path, dst: &Path) -> Result<(), OpsError> {
    if fs::symlink_metadata(dst).is_ok() {
        return Err(OpsError::Exists(
            dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        ));
    }
    let (tx, _rx) = crossbeam_channel::unbounded();
    let (_, replies) = crossbeam_channel::bounded(1);
    let ctl = Control {
        cancel: Default::default(),
        paused: Default::default(),
        replies,
    };
    let mut ctx = Ctx {
        id: 0,
        ctl: &ctl,
        events: &tx,
        policy: ConflictPolicy::Skip,
        progress: Progress::default(),
        last_emit: Instant::now(),
    };
    move_path_ctx(&mut ctx, src, dst)
}

fn copy_tree(ctx: &mut Ctx, src: &Path, dst: &Path) -> Result<(), OpsError> {
    ctx.check()?;
    let meta = fs::symlink_metadata(src)?;
    let ft = meta.file_type();
    if ft.is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(src)?, dst)?;
    } else if ft.is_dir() {
        fs::create_dir(dst)?;
        for child in fs::read_dir(src)? {
            let child = child?;
            copy_tree(ctx, &child.path(), &dst.join(child.file_name()))?;
        }
        fs::set_permissions(dst, meta.permissions())?;
        copy_xattrs(src, dst);
    } else {
        copy_file(ctx, src, dst, &meta)?;
    }
    ctx.item_done(src);
    Ok(())
}

fn copy_file(ctx: &mut Ctx, src: &Path, dst: &Path, meta: &fs::Metadata) -> Result<(), OpsError> {
    let same_volume = dst
        .parent()
        .and_then(|p| fs::metadata(p).ok())
        .is_some_and(|pm| pm.dev() == meta.dev());
    if same_volume || meta.len() < CHUNKED_THRESHOLD {
        // std::fs::copy uses APFS clonefile when possible, otherwise fcopyfile (keeps xattrs).
        fs::copy(src, dst)?;
        ctx.add_bytes(meta.len());
        return Ok(());
    }
    let mut r = File::open(src)?;
    let mut w = File::create_new(dst)?;
    let mut buf = vec![0u8; CHUNK];
    loop {
        if let Err(e) = ctx.check() {
            drop(w);
            let _ = fs::remove_file(dst);
            return Err(e);
        }
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        w.write_all(&buf[..n])?;
        ctx.add_bytes(n as u64);
    }
    w.flush()?;
    let written = w.metadata()?.len();
    if written != meta.len() {
        return Err(OpsError::Io(std::io::Error::other("size mismatch after copy")));
    }
    w.set_permissions(meta.permissions())?;
    if let Ok(m) = meta.modified() {
        let _ = w.set_modified(m);
    }
    copy_xattrs(src, dst);
    Ok(())
}

fn copy_xattrs(src: &Path, dst: &Path) {
    if let Ok(names) = xattr::list(src) {
        for n in names {
            if let Ok(Some(v)) = xattr::get(src, &n) {
                let _ = xattr::set(dst, &n, &v);
            }
        }
    }
}

pub(crate) fn remove_any(p: &Path) -> std::io::Result<()> {
    if is_real_dir(p) {
        fs::remove_dir_all(p)
    } else {
        fs::remove_file(p)
    }
}

fn is_real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::symlink_metadata(a), fs::symlink_metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        _ => false,
    }
}

/// (bytes, item count) of a tree, not following symlinks.
fn tree_size(p: &Path) -> (u64, u64) {
    let Ok(m) = fs::symlink_metadata(p) else { return (0, 0) };
    if !m.is_dir() {
        return (if m.file_type().is_symlink() { 0 } else { m.len() }, 1);
    }
    let mut total = (0, 1);
    if let Ok(rd) = fs::read_dir(p) {
        for c in rd.flatten() {
            let (b, i) = tree_size(&c.path());
            total.0 += b;
            total.1 += i;
        }
    }
    total
}
