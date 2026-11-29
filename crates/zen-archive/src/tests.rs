use super::*;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

fn no_cancel() -> AtomicBool {
    AtomicBool::new(false)
}

fn sample(root: &Path) -> PathBuf {
    let p = root.join("project");
    fs::create_dir_all(p.join("src/deep")).unwrap();
    fs::write(p.join("src/main.c"), "int main(void) { return 0; }\n").unwrap();
    fs::write(p.join("src/deep/data.bin"), vec![7u8; 300_000]).unwrap();
    fs::write(p.join("run.sh"), "#!/bin/sh\necho hi\n").unwrap();
    fs::set_permissions(p.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("src/main.c", p.join("link.c")).unwrap();
    p
}

fn tree(dir: &Path) -> Vec<String> {
    let mut v = Vec::new();
    fn walk(base: &Path, d: &Path, v: &mut Vec<String>) {
        let mut items: Vec<_> = fs::read_dir(d).unwrap().flatten().map(|e| e.path()).collect();
        items.sort();
        for p in items {
            let rel = p.strip_prefix(base).unwrap().display().to_string();
            let m = fs::symlink_metadata(&p).unwrap();
            if m.file_type().is_symlink() {
                v.push(format!("{rel} -> {}", fs::read_link(&p).unwrap().display()));
            } else if m.is_dir() {
                v.push(format!("{rel}/"));
                walk(base, &p, v);
            } else {
                v.push(format!("{rel} ({} bytes, {:o})", m.len(), m.permissions().mode() & 0o777));
            }
        }
    }
    walk(dir, dir, &mut v);
    v
}

#[test]
fn zip_round_trip_preserves_tree_modes_and_links() {
    let t = tempfile::tempdir().unwrap();
    let src = sample(t.path());
    let zip = t.path().join(zip_name_for(std::slice::from_ref(&src)));
    assert_eq!(zip.file_name().unwrap(), "project.zip");
    let mut bytes = 0;
    compress_zip(std::slice::from_ref(&src), &zip, &mut |n| bytes += n, &no_cancel()).unwrap();
    assert!(bytes >= 300_000);
    assert!(!t.path().join("project.zip.partial").exists());
    assert_eq!(detect(&zip), Some(Format::Zip));

    // Extract elsewhere: the single top folder "project" becomes the output.
    let out_dir = t.path().join("out");
    fs::create_dir(&out_dir).unwrap();
    let moved = out_dir.join("project.zip");
    fs::rename(&zip, &moved).unwrap();
    let ex = extract(&moved, ExtractMode::IntoFolder, &mut |_| {}, &no_cancel()).unwrap();
    assert_eq!(ex.outputs, vec![out_dir.join("project")]);
    assert!(ex.rejected.is_empty());
    assert_eq!(tree(&out_dir.join("project")), tree(&src));
    assert!(fs::read_dir(&out_dir).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().starts_with(".zen-extract")));
}

#[test]
fn several_sources_and_name_collisions() {
    let t = tempfile::tempdir().unwrap();
    fs::write(t.path().join("a.txt"), "a").unwrap();
    fs::write(t.path().join("b.txt"), "b").unwrap();
    let srcs = vec![t.path().join("a.txt"), t.path().join("b.txt")];
    assert_eq!(zip_name_for(&srcs), "Archive.zip");
    let zip = t.path().join("Archive.zip");
    compress_zip(&srcs, &zip, &mut |_| {}, &no_cancel()).unwrap();
    // Not a single top folder → folder named after the archive; second extract gets "(2)".
    let ex = extract(&zip, ExtractMode::IntoFolder, &mut |_| {}, &no_cancel()).unwrap();
    assert_eq!(ex.outputs, vec![t.path().join("Archive")]);
    let ex = extract(&zip, ExtractMode::IntoFolder, &mut |_| {}, &no_cancel()).unwrap();
    assert_eq!(ex.outputs, vec![t.path().join("Archive (2)")]);
    // Extract here: items land next to the archive (renamed on conflict).
    let ex = extract(&zip, ExtractMode::Here, &mut |_| {}, &no_cancel()).unwrap();
    let mut names: Vec<_> = ex.outputs.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["a (2).txt", "b (2).txt"]);
}

#[test]
fn extracts_tar_variants_made_by_system_tar() {
    let t = tempfile::tempdir().unwrap();
    let src = sample(t.path());
    for (flag, ext, fmt) in [("", "tar", Format::Tar), ("z", "tar.gz", Format::TarGz), ("J", "tar.xz", Format::TarXz), ("j", "tar.bz2", Format::TarBz2)] {
        let ar = t.path().join(format!("p.{ext}"));
        let ok = Command::new("/usr/bin/tar")
            .arg(format!("-c{flag}f"))
            .arg(&ar)
            .arg("-C")
            .arg(t.path())
            .arg("project")
            .env("COPYFILE_DISABLE", "1")
            .status()
            .unwrap()
            .success();
        assert!(ok, "tar {ext}");
        assert_eq!(detect(&ar), Some(fmt), "{ext}");
        let ex = extract(&ar, ExtractMode::IntoFolder, &mut |_| {}, &no_cancel()).unwrap();
        assert_eq!(ex.outputs, vec![t.path().join("project (2)")], "{ext}");
        assert_eq!(tree(&ex.outputs[0]), tree(&src), "{ext}");
        fs::remove_dir_all(&ex.outputs[0]).unwrap();
    }
}

#[test]
fn extracts_ditto_zip_and_plain_gz() {
    let t = tempfile::tempdir().unwrap();
    let src = sample(t.path());
    let zip = t.path().join("ditto.zip");
    let ok = Command::new("/usr/bin/ditto").args(["-c", "-k", "--keepParent"]).arg(&src).arg(&zip).status().unwrap().success();
    assert!(ok);
    let ex = extract(&zip, ExtractMode::IntoFolder, &mut |_| {}, &no_cancel()).unwrap();
    assert!(ex.outputs[0].join("src/main.c").exists());

    let gz = t.path().join("notes.txt.gz");
    let mut enc = flate2::write::GzEncoder::new(File::create(&gz).unwrap(), flate2::Compression::default());
    enc.write_all(b"hello gz").unwrap();
    enc.finish().unwrap();
    let ex = extract(&gz, ExtractMode::IntoFolder, &mut |_| {}, &no_cancel()).unwrap();
    // A single file is not a folder → wrapped in a folder named after the archive.
    assert_eq!(fs::read_to_string(ex.outputs[0].join("notes.txt")).unwrap(), "hello gz");
}

#[test]
fn rejects_path_traversal() {
    let t = tempfile::tempdir().unwrap();
    let zip = t.path().join("evil.zip");
    {
        let mut zw = zip::ZipWriter::new(File::create(&zip).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        zw.start_file("../escape.txt", o).unwrap();
        zw.write_all(b"pwned").unwrap();
        zw.start_file("/abs.txt", o).unwrap();
        zw.write_all(b"pwned").unwrap();
        zw.add_symlink("ok/bad-link", "../../outside", o).unwrap();
        zw.start_file("ok/good.txt", o).unwrap();
        zw.write_all(b"fine").unwrap();
        zw.finish().unwrap();
    }
    let ex = extract(&zip, ExtractMode::IntoFolder, &mut |_| {}, &no_cancel()).unwrap();
    assert_eq!(ex.rejected.len(), 3, "{:?}", ex.rejected);
    assert!(!t.path().join("escape.txt").exists());
    assert!(!Path::new("/abs.txt").exists() || fs::read("/abs.txt").map(|b| b != b"pwned").unwrap_or(true));
    assert_eq!(fs::read_to_string(ex.outputs[0].join("good.txt")).unwrap(), "fine");
}

#[test]
fn cancel_and_corruption_leave_nothing() {
    let t = tempfile::tempdir().unwrap();
    let src = sample(t.path());
    let zip = t.path().join("p.zip");
    let cancel = AtomicBool::new(true);
    assert!(matches!(compress_zip(std::slice::from_ref(&src), &zip, &mut |_| {}, &cancel), Err(ArchiveError::Cancelled)));
    assert!(!zip.exists() && !t.path().join("p.zip.partial").exists());

    compress_zip(std::slice::from_ref(&src), &zip, &mut |_| {}, &no_cancel()).unwrap();
    let before: Vec<_> = fs::read_dir(t.path()).unwrap().flatten().map(|e| e.file_name()).collect();
    assert!(matches!(extract(&zip, ExtractMode::IntoFolder, &mut |_| {}, &cancel), Err(ArchiveError::Cancelled)));
    let after: Vec<_> = fs::read_dir(t.path()).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(before.len(), after.len(), "no staging folder or output left behind");

    // Truncate the archive → corrupt.
    let bytes = fs::read(&zip).unwrap();
    let bad = t.path().join("bad.zip");
    fs::write(&bad, &bytes[..bytes.len() / 2]).unwrap();
    assert!(matches!(extract(&bad, ExtractMode::IntoFolder, &mut |_| {}, &no_cancel()), Err(ArchiveError::Corrupt(_))));
    let tgz = t.path().join("bad.tar.gz");
    fs::write(&tgz, [0x1f, 0x8b, 8, 0, 1, 2, 3, 4, 5, 6, 7]).unwrap();
    assert!(matches!(extract(&tgz, ExtractMode::IntoFolder, &mut |_| {}, &no_cancel()), Err(ArchiveError::Corrupt(_))));
}

#[test]
fn names() {
    assert_eq!(extract_dir_name(Path::new("/x/photos.tar.gz")), "photos");
    assert_eq!(extract_dir_name(Path::new("/x/Firmware v2.ZIP")), "Firmware v2");
    assert_eq!(extract_dir_name(Path::new("/x/log.txt.gz")), "log.txt");
    assert!(is_archive_name(Path::new("a.tbz2")));
    assert!(!is_archive_name(Path::new("a.txt")));
    assert!(safe_link(Path::new("a/b/link"), Path::new("../c")));
    assert!(!safe_link(Path::new("a/link"), Path::new("../../c")));
    assert!(!safe_link(Path::new("link"), Path::new("/etc/passwd")));
}
