use super::*;
use std::fs;
use std::path::Path;
use std::time::Duration;

fn job(kind: JobKind, sources: &[&Path], dest: Option<&Path>, policy: ConflictPolicy) -> Job {
    Job {
        kind,
        sources: sources.iter().map(|p| p.to_path_buf()).collect(),
        dest: dest.map(Path::to_path_buf),
        policy,
    }
}

fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let a = t.path().join("a");
    let b = t.path().join("b");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    (t, a, b)
}

#[test]
fn copy_file_and_tree_with_progress() {
    let (_t, a, b) = setup();
    fs::write(a.join("f.txt"), b"hello").unwrap();
    fs::create_dir_all(a.join("d/sub")).unwrap();
    fs::write(a.join("d/sub/g.txt"), b"world!").unwrap();
    std::os::unix::fs::symlink("f.txt", a.join("d/link")).unwrap();

    let (s, events) = run_blocking(job(
        JobKind::Copy,
        &[&a.join("f.txt"), &a.join("d")],
        Some(&b),
        ConflictPolicy::Ask,
    ));
    assert!(s.failures.is_empty(), "{:?}", s.failures);
    assert_eq!(fs::read(b.join("f.txt")).unwrap(), b"hello");
    assert_eq!(fs::read(b.join("d/sub/g.txt")).unwrap(), b"world!");
    assert!(fs::symlink_metadata(b.join("d/link")).unwrap().file_type().is_symlink());
    assert_eq!(s.outputs, vec![b.join("f.txt"), b.join("d")]);
    assert!(a.join("f.txt").exists());

    let last = events
        .iter()
        .rev()
        .find_map(|e| match e {
            OpsEvent::Progress { progress, .. } => Some(progress.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(last.bytes_done, 11);
    assert_eq!(last.bytes_total, 11);
    assert_eq!(last.items_done, last.items_total);
}

#[test]
fn copy_into_same_folder_keeps_both() {
    let (_t, a, _b) = setup();
    fs::write(a.join("f.txt"), b"x").unwrap();
    let (s, _) = run_blocking(job(JobKind::Copy, &[&a.join("f.txt")], Some(&a), ConflictPolicy::Ask));
    assert_eq!(s.outputs, vec![a.join("f (2).txt")]);
}

#[test]
fn conflict_policies() {
    let (_t, a, b) = setup();
    fs::write(a.join("f.txt"), b"new").unwrap();
    fs::write(b.join("f.txt"), b"old").unwrap();
    let src = a.join("f.txt");

    let (s, _) = run_blocking(job(JobKind::Copy, &[&src], Some(&b), ConflictPolicy::Skip));
    assert!(s.outputs.is_empty());
    assert_eq!(fs::read(b.join("f.txt")).unwrap(), b"old");

    // Ask with nobody listening behaves like Skip.
    let (s, _) = run_blocking(job(JobKind::Copy, &[&src], Some(&b), ConflictPolicy::Ask));
    assert!(s.outputs.is_empty());

    let (s, _) = run_blocking(job(JobKind::Copy, &[&src], Some(&b), ConflictPolicy::KeepBoth));
    assert_eq!(s.outputs, vec![b.join("f (2).txt")]);
    assert_eq!(fs::read(b.join("f (2).txt")).unwrap(), b"new");

    let (s, _) = run_blocking(job(JobKind::Copy, &[&src], Some(&b), ConflictPolicy::Replace));
    assert_eq!(s.outputs, vec![b.join("f.txt")]);
    assert_eq!(fs::read(b.join("f.txt")).unwrap(), b"new");
    assert!(s.undo.is_none(), "overwrites are not undoable");
}

fn answer_replace(kind: JobKind, src: &Path, dest: &Path, before_reply: impl Fn(&JobHandle)) -> Summary {
    let (tx, rx) = crossbeam_channel::unbounded();
    let h = OpsQueue::new(tx).submit(job(kind, &[src], Some(dest), ConflictPolicy::Ask));
    loop {
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            OpsEvent::Conflict { .. } => {
                before_reply(&h);
                h.resolve(ConflictReply { choice: ConflictChoice::Replace, apply_to_all: false });
            }
            OpsEvent::Finished { summary, .. } => return summary,
            _ => {}
        }
    }
}

#[test]
fn replace_keeps_destination_if_source_disappears() {
    for kind in [JobKind::Copy, JobKind::Move] {
        let (_t, a, b) = setup();
        let src = a.join("report.txt");
        let dst = b.join("report.txt");
        fs::write(&src, b"new").unwrap();
        fs::write(&dst, b"old").unwrap();
        let summary = answer_replace(kind, &src, &b, |_| fs::rename(&src, a.join("renamed.txt")).unwrap());
        assert_eq!(summary.failures.len(), 1);
        assert!(summary.outputs.is_empty() && summary.undo.is_none());
        assert_eq!(fs::read(&dst).unwrap(), b"old");
        assert_eq!(fs::read(a.join("renamed.txt")).unwrap(), b"new");
        assert_eq!(fs::read_dir(&b).unwrap().count(), 1);
    }
}

#[test]
fn cancelling_at_replace_keeps_both_files() {
    for kind in [JobKind::Copy, JobKind::Move] {
        let (_t, a, b) = setup();
        fs::write(a.join("x"), b"new").unwrap();
        fs::write(b.join("x"), b"old").unwrap();
        let summary = answer_replace(kind, &a.join("x"), &b, JobHandle::cancel);
        assert!(summary.cancelled && summary.failures.is_empty());
        assert!(summary.outputs.is_empty() && summary.undo.is_none());
        assert_eq!(fs::read(a.join("x")).unwrap(), b"new");
        assert_eq!(fs::read(b.join("x")).unwrap(), b"old");
    }
}

#[test]
fn replace_preserves_both_items_on_file_folder_conflicts() {
    let (_t, a, b) = setup();
    fs::write(a.join("x"), b"file").unwrap();
    fs::create_dir(b.join("x")).unwrap();
    fs::write(b.join("x/child"), b"child").unwrap();
    for (src, dest) in [(&a, &b), (&b, &a)] {
        let (s, _) = run_blocking(job(JobKind::Copy, &[&src.join("x")], Some(dest), ConflictPolicy::Replace));
        assert_eq!(s.failures.len(), 1);
        assert_eq!(fs::read(a.join("x")).unwrap(), b"file");
        assert_eq!(fs::read(b.join("x/child")).unwrap(), b"child");
    }
}

#[test]
fn replace_by_move_replaces_the_link_not_its_target() {
    let (_t, a, b) = setup();
    fs::write(a.join("x"), b"new").unwrap();
    fs::write(b.join("original"), b"old").unwrap();
    std::os::unix::fs::symlink("original", b.join("x")).unwrap();
    let (s, _) = run_blocking(job(JobKind::Move, &[&a.join("x")], Some(&b), ConflictPolicy::Replace));
    assert!(s.failures.is_empty() && s.undo.is_none());
    assert_eq!(s.outputs, vec![b.join("x")]);
    assert!(!a.join("x").exists());
    assert_eq!(fs::read(b.join("x")).unwrap(), b"new");
    assert_eq!(fs::read(b.join("original")).unwrap(), b"old");
}

#[test]
fn replace_merges_folders() {
    let (_t, a, b) = setup();
    fs::create_dir_all(a.join("d")).unwrap();
    fs::write(a.join("d/one"), b"1").unwrap();
    fs::create_dir_all(b.join("d")).unwrap();
    fs::write(b.join("d/two"), b"2").unwrap();
    let (s, _) = run_blocking(job(JobKind::Move, &[&a.join("d")], Some(&b), ConflictPolicy::Replace));
    assert!(s.failures.is_empty());
    assert!(b.join("d/one").exists() && b.join("d/two").exists());
    assert!(!a.join("d").exists());
}

#[test]
fn ask_conflict_round_trip_through_queue() {
    let (_t, a, b) = setup();
    fs::write(a.join("x"), b"new").unwrap();
    fs::write(a.join("y"), b"new").unwrap();
    fs::write(b.join("x"), b"old").unwrap();
    fs::write(b.join("y"), b"old").unwrap();
    let (tx, rx) = crossbeam_channel::unbounded();
    let q = OpsQueue::new(tx);
    let h = q.submit(job(JobKind::Copy, &[&a.join("x"), &a.join("y")], Some(&b), ConflictPolicy::Ask));
    let mut conflicts = 0;
    let summary = loop {
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            OpsEvent::Conflict { request, .. } => {
                conflicts += 1;
                assert_eq!(request.dst, b.join("x"));
                h.resolve(ConflictReply { choice: ConflictChoice::Replace, apply_to_all: true });
            }
            OpsEvent::Finished { summary, .. } => break summary,
            _ => {}
        }
    };
    assert_eq!(conflicts, 1, "apply_to_all answers the second conflict");
    assert_eq!(summary.outputs.len(), 2);
    assert_eq!(fs::read(b.join("y")).unwrap(), b"new");
}

#[test]
fn cannot_copy_folder_into_itself() {
    let (_t, a, _b) = setup();
    fs::create_dir(a.join("inner")).unwrap();
    let (s, _) = run_blocking(job(JobKind::Copy, &[&a], Some(&a.join("inner")), ConflictPolicy::Ask));
    assert_eq!(s.failures.len(), 1);
}

#[test]
fn cancel_before_start() {
    let (_t, a, b) = setup();
    fs::write(a.join("f"), b"x").unwrap();
    let (tx, rx) = crossbeam_channel::unbounded();
    let q = OpsQueue::new(tx);
    let h = q.submit(job(JobKind::Copy, &[&a.join("f")], Some(&b), ConflictPolicy::Ask));
    h.set_paused(true);
    h.cancel();
    let s = loop {
        if let OpsEvent::Finished { summary, .. } = rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            break summary;
        }
    };
    // The worker may already have finished the tiny copy; either way it must terminate.
    assert!(s.cancelled || s.outputs.len() == 1);
}

#[test]
fn rename_new_and_undo() {
    let (_t, a, _b) = setup();
    let mut j = UndoJournal::default();

    let (s, _) = run_blocking(job(JobKind::NewFolder { name: "New folder".into() }, &[], Some(&a), ConflictPolicy::Ask));
    let folder = s.outputs[0].clone();
    assert!(folder.is_dir());
    j.push(s.undo.unwrap());

    let (s, _) = run_blocking(job(JobKind::NewFolder { name: "New folder".into() }, &[], Some(&a), ConflictPolicy::Ask));
    assert_eq!(s.outputs[0], a.join("New folder (2)"));

    let (s, _) = run_blocking(job(JobKind::Rename { new_name: "Renamed".into() }, &[&folder], None, ConflictPolicy::Ask));
    assert!(a.join("Renamed").is_dir());
    j.push(s.undo.unwrap());

    let (s, _) = run_blocking(job(JobKind::Rename { new_name: "New folder (2)".into() }, &[&a.join("Renamed")], None, ConflictPolicy::Ask));
    assert_eq!(s.failures.len(), 1, "rename onto existing name fails");

    let (s, _) = run_blocking(job(JobKind::Rename { new_name: "a/b".into() }, &[&a.join("Renamed")], None, ConflictPolicy::Ask));
    assert_eq!(s.failures.len(), 1, "slash is invalid");

    // Undo rename, then redo it.
    let inv = reverse(&j.take_undo().unwrap()).unwrap();
    assert!(folder.is_dir());
    j.undone(inv);
    let inv = reverse(&j.take_redo().unwrap()).unwrap();
    assert!(a.join("Renamed").is_dir());
    j.redone(inv);
    assert_eq!(j.peek_undo().unwrap().verb(), "Rename");
}

#[test]
fn case_only_rename() {
    let (_t, a, _b) = setup();
    fs::write(a.join("readme"), b"").unwrap();
    let (s, _) = run_blocking(job(JobKind::Rename { new_name: "README".into() }, &[&a.join("readme")], None, ConflictPolicy::Ask));
    assert!(s.failures.is_empty(), "{:?}", s.failures);
    let names: Vec<_> = fs::read_dir(&a).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names, vec![std::ffi::OsString::from("README")]);
}

#[test]
fn move_and_undo_move() {
    let (_t, a, b) = setup();
    fs::write(a.join("f"), b"x").unwrap();
    let (s, _) = run_blocking(job(JobKind::Move, &[&a.join("f")], Some(&b), ConflictPolicy::Ask));
    assert!(b.join("f").exists() && !a.join("f").exists());
    reverse(&s.undo.unwrap()).unwrap();
    assert!(a.join("f").exists() && !b.join("f").exists());
}

#[test]
fn trash_and_put_back() {
    let (_t, a, _b) = setup();
    let f = a.join("zen-ops-trash-test.txt");
    fs::write(&f, b"x").unwrap();
    let (s, _) = run_blocking(job(JobKind::Trash, &[&f], None, ConflictPolicy::Ask));
    assert!(!f.exists());
    let inv = reverse(&s.undo.unwrap()).unwrap();
    assert!(f.exists());
    assert_eq!(inv, UndoRecord::Untrashed(vec![f.clone()]));
}

#[test]
fn delete_permanently() {
    let (_t, a, _b) = setup();
    fs::create_dir_all(a.join("d/e")).unwrap();
    let (s, _) = run_blocking(job(JobKind::DeletePermanently, &[&a.join("d")], None, ConflictPolicy::Ask));
    assert!(s.failures.is_empty());
    assert!(!a.join("d").exists());
    assert!(s.undo.is_none());
}

#[test]
fn compress_extract_and_undo() {
    let (_t, a, _b) = setup();
    fs::create_dir_all(a.join("proj/src")).unwrap();
    fs::write(a.join("proj/src/main.c"), b"int main;").unwrap();
    let (s, _) = run_blocking(job(JobKind::Compress { name: "proj.zip".into() }, &[&a.join("proj")], Some(&a), ConflictPolicy::Ask));
    assert!(s.failures.is_empty(), "{:?}", s.failures);
    assert_eq!(s.outputs, vec![a.join("proj.zip")]);
    let zip = a.join("proj.zip");
    // Extract next to the original folder → "proj (2)" (single top folder rule + collision).
    let (s, events) = run_blocking(job(JobKind::Extract { here: false }, &[&zip], None, ConflictPolicy::Ask));
    assert!(s.failures.is_empty(), "{:?}", s.failures);
    assert_eq!(s.outputs, vec![a.join("proj (2)")]);
    assert_eq!(fs::read(a.join("proj (2)/src/main.c")).unwrap(), b"int main;");
    assert!(events.iter().any(|e| matches!(e, OpsEvent::Progress { progress, .. } if progress.bytes_done > 0)));
    // Undo extraction (moves the output to the Trash).
    reverse(&s.undo.unwrap()).unwrap();
    assert!(!a.join("proj (2)").exists());
}

#[test]
fn extract_corrupt_reports_failure() {
    let (_t, a, _b) = setup();
    fs::write(a.join("bad.zip"), b"PK\x03\x04 definitely not a zip").unwrap();
    let (s, _) = run_blocking(job(JobKind::Extract { here: true }, &[&a.join("bad.zip")], None, ConflictPolicy::Ask));
    assert_eq!(s.failures.len(), 1);
    assert!(s.failures[0].1.contains("damaged"), "{}", s.failures[0].1);
}

#[test]
fn restore_moves_to_targets() {
    let (_t, a, b) = setup();
    fs::write(a.join("trashed.txt"), b"x").unwrap();
    let target = b.join("deep/restored.txt");
    let (s, _) = run_blocking(job(JobKind::RestoreFromTrash { targets: vec![target.clone()] }, &[&a.join("trashed.txt")], None, ConflictPolicy::Ask));
    assert!(s.failures.is_empty());
    assert!(target.exists() && !a.join("trashed.txt").exists());
    assert_eq!(s.undo, Some(UndoRecord::Untrashed(vec![target])));
}

fn rename_many(sources: &[&Path], names: &[&str]) -> Summary {
    let kind = JobKind::RenameMany { names: names.iter().map(|n| n.to_string()).collect() };
    run_blocking(job(kind, sources, None, ConflictPolicy::Ask)).0
}

#[test]
fn rename_many_can_swap_names_and_undo_in_one_step() {
    let (_t, a, _b) = setup();
    fs::write(a.join("1.txt"), b"one").unwrap();
    fs::write(a.join("2.txt"), b"two").unwrap();
    let s = rename_many(&[&a.join("1.txt"), &a.join("2.txt")], &["2.txt", "1.txt"]);
    assert!(s.failures.is_empty(), "{:?}", s.failures);
    assert_eq!(fs::read(a.join("1.txt")).unwrap(), b"two");
    let inverse = reverse(&s.undo.unwrap()).unwrap();
    assert_eq!(fs::read(a.join("1.txt")).unwrap(), b"one");
    reverse(&inverse).unwrap();
    assert_eq!(fs::read(a.join("1.txt")).unwrap(), b"two");
}

#[test]
fn rename_many_changes_nothing_if_any_name_is_taken() {
    let (_t, a, _b) = setup();
    for n in ["1.txt", "2.txt", "keep.txt"] {
        fs::write(a.join(n), n).unwrap();
    }
    let s = rename_many(&[&a.join("1.txt"), &a.join("2.txt")], &["new.txt", "keep.txt"]);
    assert_eq!(s.failures.len(), 1);
    assert!(s.undo.is_none());
    assert!(a.join("1.txt").exists() && a.join("2.txt").exists() && !a.join("new.txt").exists());
    assert_eq!(fs::read(a.join("keep.txt")).unwrap(), b"keep.txt");
}

#[test]
fn rename_many_never_writes_over_a_leftover_temporary_file() {
    let (_t, a, _b) = setup();
    fs::write(a.join("1.txt"), b"one").unwrap();
    // The name another rename of this process would have used for its first item.
    let other = a.join(format!(".zen-rename-{}-0", std::process::id()));
    fs::write(&other, b"someone else's file").unwrap();
    let s = rename_many(&[&a.join("1.txt")], &["new.txt"]);
    assert!(s.failures.is_empty(), "{:?}", s.failures);
    assert_eq!(fs::read(&other).unwrap(), b"someone else's file");
    assert_eq!(fs::read(a.join("new.txt")).unwrap(), b"one");
}

#[test]
fn rename_many_leaves_unchanged_names_alone() {
    let (_t, a, _b) = setup();
    fs::write(a.join("spaced "), b"s").unwrap();
    fs::write(a.join("1.txt"), b"one").unwrap();
    let s = rename_many(&[&a.join("spaced "), &a.join("1.txt")], &["spaced ", "2.txt"]);
    assert!(s.failures.is_empty(), "{:?}", s.failures);
    assert!(a.join("spaced ").exists() && a.join("2.txt").exists());
}

/// Needs a case-sensitive volume: `ZEN_CASE_SENSITIVE_DIR=/Volumes/X cargo test -- --ignored`.
#[test]
#[ignore]
fn rename_many_keeps_a_differently_cased_file_on_a_case_sensitive_disk() {
    let t = tempfile::tempdir_in(std::env::var("ZEN_CASE_SENSITIVE_DIR").unwrap()).unwrap();
    let d = t.path();
    for n in ["a.txt", "A.txt", "b.txt"] {
        fs::write(d.join(n), n).unwrap();
    }
    assert_eq!(fs::read(d.join("a.txt")).unwrap(), b"a.txt", "this volume isn't case-sensitive");
    let s = rename_many(&[&d.join("a.txt"), &d.join("b.txt")], &["c.txt", "A.txt"]);
    assert_eq!(s.failures.len(), 1, "the rename should be refused");
    assert_eq!(fs::read(d.join("A.txt")).unwrap(), b"A.txt");
    assert!(d.join("a.txt").exists() && d.join("b.txt").exists());
}
