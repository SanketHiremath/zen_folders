//! Compress to ZIP and extract zip / tar / tar.gz / tar.xz / tar.bz2 / gz, with progress,
//! cancellation, staging (no partial output) and path-traversal ("zip-slip") protection.
#![forbid(unsafe_code)]

use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use zen_core::paths::unique_name;

const CHUNK: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Zip,
    Tar,
    TarGz,
    TarXz,
    TarBz2,
    Gz,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtractMode {
    /// Into a new sibling folder named after the archive (or the archive's single top folder).
    IntoFolder,
    /// Directly next to the archive.
    Here,
}

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("{}", zen_core::i18n::tr("This archive is damaged or incomplete"))]
    Corrupt(String),
    #[error("{}", zen_core::i18n::tr("Password-protected archives aren't supported yet"))]
    Encrypted,
    #[error("{}", zen_core::i18n::tr("This archive format isn't supported"))]
    Unsupported,
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("{}", zen_core::i18n::tr("cancelled"))]
    Cancelled,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Extracted {
    /// Top-level items created next to the archive.
    pub outputs: Vec<PathBuf>,
    /// Entry names skipped because they would escape the destination.
    pub rejected: Vec<String>,
    pub files: u64,
}

fn lower_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()
}

const SUFFIXES: &[(&str, Format)] = &[
    (".tar.gz", Format::TarGz),
    (".tgz", Format::TarGz),
    (".tar.xz", Format::TarXz),
    (".txz", Format::TarXz),
    (".tar.bz2", Format::TarBz2),
    (".tbz2", Format::TarBz2),
    (".tbz", Format::TarBz2),
    (".tar", Format::Tar),
    (".zip", Format::Zip),
    (".gz", Format::Gz),
];

/// Format by extension, confirmed by magic bytes.
pub fn detect(path: &Path) -> Option<Format> {
    let name = lower_name(path);
    let fmt = SUFFIXES.iter().find(|(s, _)| name.ends_with(s)).map(|(_, f)| *f)?;
    let mut head = [0u8; 262];
    let n = File::open(path).and_then(|mut f| f.read(&mut head)).ok()?;
    let head = &head[..n];
    let ok = match fmt {
        Format::Zip => head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06"),
        Format::TarGz | Format::Gz => head.starts_with(&[0x1f, 0x8b]),
        Format::TarXz => head.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0x00]),
        Format::TarBz2 => head.starts_with(b"BZh"),
        Format::Tar => head.len() >= 262 && &head[257..262] == b"ustar",
    };
    ok.then_some(fmt)
}

/// True if `path` looks like an archive Zen can extract (by name only; cheap for menus).
pub fn is_archive_name(path: &Path) -> bool {
    let name = lower_name(path);
    SUFFIXES.iter().any(|(s, _)| name.ends_with(s))
}

/// `Report.zip` for one item, `Archive.zip` for several.
pub fn zip_name_for(sources: &[PathBuf]) -> String {
    match sources {
        [one] => {
            let stem = if one.is_dir() {
                one.file_name().map(|n| n.to_string_lossy().into_owned())
            } else {
                one.file_stem().map(|n| n.to_string_lossy().into_owned())
            };
            format!("{}.zip", stem.unwrap_or_else(|| "Archive".into()))
        }
        _ => "Archive.zip".into(),
    }
}

/// Folder name for "Extract all": the archive name without its archive suffix.
pub fn extract_dir_name(archive: &Path) -> String {
    let name = archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let lower = name.to_lowercase();
    for (s, _) in SUFFIXES {
        if lower.ends_with(s) && lower.len() > s.len() {
            return name[..name.len() - s.len()].to_string();
        }
    }
    name
}

/// Total for progress: uncompressed bytes for zip; archive size for streamed formats.
pub fn progress_total(archive: &Path) -> u64 {
    if detect(archive) == Some(Format::Zip) {
        if let Ok(mut z) = File::open(archive).map_err(ArchiveError::from).and_then(|f| zip::ZipArchive::new(BufReader::new(f)).map_err(zip_err)) {
            return (0..z.len()).filter_map(|i| z.by_index(i).ok().map(|f| f.size())).sum();
        }
    }
    fs::metadata(archive).map(|m| m.len()).unwrap_or(0)
}

/// Normalizes an entry path; `None` if it is absolute or climbs out with `..`.
fn safe_rel(name: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in Path::new(name).components() {
        match c {
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

/// A symlink target is allowed only if it stays inside the extraction root.
fn safe_link(entry_rel: &Path, target: &Path) -> bool {
    if target.is_absolute() {
        return false;
    }
    let mut depth: i64 = entry_rel.parent().map(|p| p.components().count() as i64).unwrap_or(0);
    for c in target.components() {
        match c {
            Component::ParentDir => depth -= 1,
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            _ => return false,
        }
        if depth < 0 {
            return false;
        }
    }
    true
}

fn check(cancel: &AtomicBool) -> Result<(), ArchiveError> {
    if cancel.load(Ordering::Relaxed) {
        Err(ArchiveError::Cancelled)
    } else {
        Ok(())
    }
}

fn copy_chunked(r: &mut dyn Read, w: &mut dyn Write, progress: &mut dyn FnMut(u64), cancel: &AtomicBool) -> Result<u64, ArchiveError> {
    let mut buf = vec![0u8; CHUNK];
    let mut total = 0;
    loop {
        check(cancel)?;
        let n = r.read(&mut buf).map_err(corrupt_io)?;
        if n == 0 {
            return Ok(total);
        }
        w.write_all(&buf[..n])?;
        total += n as u64;
        progress(n as u64);
    }
}

fn corrupt_io(e: io::Error) -> ArchiveError {
    match e.kind() {
        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidInput => ArchiveError::Corrupt(e.to_string()),
        _ => ArchiveError::Io(e),
    }
}

fn zip_err(e: zip::result::ZipError) -> ArchiveError {
    use zip::result::ZipError as Z;
    match e {
        Z::Io(io) => corrupt_io(io),
        Z::UnsupportedArchive(msg) if msg == Z::PASSWORD_REQUIRED => ArchiveError::Encrypted,
        Z::InvalidPassword => ArchiveError::Encrypted,
        Z::UnsupportedArchive(_) | Z::CompressionMethodNotSupported(_) => ArchiveError::Unsupported,
        other => ArchiveError::Corrupt(other.to_string()),
    }
}

fn zip_time(t: std::time::SystemTime) -> zip::DateTime {
    use chrono::{Datelike, Local, Timelike};
    let d: chrono::DateTime<Local> = t.into();
    let y = d.year().clamp(1980, 2107) as u16;
    zip::DateTime::from_date_and_time(y, d.month() as u8, d.day() as u8, d.hour() as u8, d.minute() as u8, d.second() as u8)
        .unwrap_or_default()
}

fn from_zip_time(dt: zip::DateTime) -> Option<std::time::SystemTime> {
    use chrono::{Local, NaiveDate, TimeZone};
    let nd = NaiveDate::from_ymd_opt(dt.year() as i32, dt.month() as u32, dt.day() as u32)?
        .and_hms_opt(dt.hour() as u32, dt.minute() as u32, dt.second() as u32)?;
    Local.from_local_datetime(&nd).single().map(Into::into)
}

// ---------------------------------------------------------------- compress

/// Creates `dest` (a .zip) from `sources`. Each source keeps its own name at the archive root.
pub fn compress_zip(sources: &[PathBuf], dest: &Path, progress: &mut dyn FnMut(u64), cancel: &AtomicBool) -> Result<(), ArchiveError> {
    let partial = dest.with_extension("zip.partial");
    let result = (|| {
        let file = File::create(&partial)?;
        let mut zw = zip::ZipWriter::new(io::BufWriter::new(file));
        for src in sources {
            let base = src.parent().unwrap_or(Path::new("/"));
            add_tree(&mut zw, base, src, progress, cancel)?;
        }
        zw.finish().map_err(zip_err)?.flush()?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            fs::rename(&partial, dest)?;
            Ok(())
        }
        Err(e) => {
            let _ = fs::remove_file(&partial);
            Err(e)
        }
    }
}

fn add_tree<W: Write + io::Seek>(zw: &mut zip::ZipWriter<W>, base: &Path, path: &Path, progress: &mut dyn FnMut(u64), cancel: &AtomicBool) -> Result<(), ArchiveError> {
    use std::os::unix::fs::PermissionsExt;
    check(cancel)?;
    let meta = fs::symlink_metadata(path)?;
    let rel = path.strip_prefix(base).unwrap_or(path);
    let name = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
    let mut opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(meta.permissions().mode() & 0o7777);
    if let Ok(m) = meta.modified() {
        opts = opts.last_modified_time(zip_time(m));
    }
    let ft = meta.file_type();
    if ft.is_symlink() {
        let target = fs::read_link(path)?;
        zw.add_symlink(name, target.to_string_lossy(), opts).map_err(zip_err)?;
    } else if ft.is_dir() {
        zw.add_directory(format!("{name}/"), opts).map_err(zip_err)?;
        let mut children: Vec<_> = fs::read_dir(path)?.flatten().map(|e| e.path()).collect();
        children.sort();
        for c in children {
            add_tree(zw, base, &c, progress, cancel)?;
        }
    } else {
        // Large-file (zip64) records are enabled automatically when needed.
        let opts = opts.large_file(meta.len() >= u32::MAX as u64);
        zw.start_file(name, opts).map_err(zip_err)?;
        let mut f = File::open(path)?;
        copy_chunked(&mut f, zw, progress, cancel)?;
    }
    Ok(())
}

// ---------------------------------------------------------------- extract

/// Extracts `archive` next to itself. Output is staged in a hidden temp folder and only moved
/// into place on success, so failures and cancellation leave nothing behind.
pub fn extract(archive: &Path, mode: ExtractMode, progress: &mut dyn FnMut(u64), cancel: &AtomicBool) -> Result<Extracted, ArchiveError> {
    let fmt = detect(archive).ok_or(ArchiveError::Unsupported)?;
    let parent = archive.parent().ok_or(ArchiveError::Unsupported)?.to_path_buf();
    let stage = unique_name(&parent, &format!(".zen-extract-{}", std::process::id()));
    fs::create_dir(&stage)?;
    let result = (|| {
        let mut out = Extracted::default();
        match fmt {
            Format::Zip => extract_zip(archive, &stage, &mut out, progress, cancel)?,
            Format::Gz => {
                let name = extract_dir_name(archive);
                let mut r = flate2::read::GzDecoder::new(BufReader::new(File::open(archive)?));
                let mut w = File::create(stage.join(&name))?;
                copy_chunked(&mut r, &mut w, progress, cancel)?;
                out.files = 1;
            }
            _ => extract_tar(archive, fmt, &stage, &mut out, progress, cancel)?,
        }
        place(archive, &parent, &stage, mode, &mut out)?;
        Ok(out)
    })();
    let _ = fs::remove_dir_all(&stage);
    result
}

/// Moves staged content into its final place.
fn place(archive: &Path, parent: &Path, stage: &Path, mode: ExtractMode, out: &mut Extracted) -> Result<(), ArchiveError> {
    let tops: Vec<PathBuf> = fs::read_dir(stage)?.flatten().map(|e| e.path()).collect();
    match mode {
        ExtractMode::Here => {
            for t in tops {
                let name = t.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let dest = unique_name(parent, &name);
                fs::rename(&t, &dest)?;
                out.outputs.push(dest);
            }
        }
        ExtractMode::IntoFolder => {
            let single_dir = tops.len() == 1 && fs::symlink_metadata(&tops[0]).is_ok_and(|m| m.is_dir());
            if single_dir {
                let name = tops[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let dest = unique_name(parent, &name);
                fs::rename(&tops[0], &dest)?;
                out.outputs.push(dest);
            } else {
                let dest = unique_name(parent, &extract_dir_name(archive));
                fs::create_dir(&dest)?;
                for t in tops {
                    if let Some(n) = t.file_name() {
                        fs::rename(&t, dest.join(n))?;
                    }
                }
                out.outputs.push(dest);
            }
        }
    }
    Ok(())
}

fn set_mode_and_time(path: &Path, mode: Option<u32>, mtime: Option<std::time::SystemTime>) {
    use std::os::unix::fs::PermissionsExt;
    if let Some(m) = mode {
        let m = m & 0o777;
        if m != 0 {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(m));
        }
    }
    if let Some(t) = mtime {
        if let Ok(f) = File::open(path) {
            let _ = f.set_times(fs::FileTimes::new().set_modified(t).set_accessed(t));
        }
    }
}

fn extract_zip(archive: &Path, stage: &Path, out: &mut Extracted, progress: &mut dyn FnMut(u64), cancel: &AtomicBool) -> Result<(), ArchiveError> {
    let mut z = zip::ZipArchive::new(BufReader::new(File::open(archive)?)).map_err(zip_err)?;
    let mut dir_times = Vec::new();
    for i in 0..z.len() {
        check(cancel)?;
        let mut f = z.by_index(i).map_err(zip_err)?;
        if f.encrypted() {
            return Err(ArchiveError::Encrypted);
        }
        let raw = f.name().map_err(zip_err)?.to_string();
        let Some(rel) = safe_rel(&raw) else {
            out.rejected.push(raw);
            continue;
        };
        let target = stage.join(&rel);
        let mode = f.unix_mode();
        let mtime = f.last_modified().and_then(from_zip_time);
        if f.is_dir() {
            fs::create_dir_all(&target)?;
            dir_times.push((target, mode, mtime));
            continue;
        }
        if let Some(p) = target.parent() {
            fs::create_dir_all(p)?;
        }
        if f.is_symlink() {
            let mut t = String::new();
            f.read_to_string(&mut t).map_err(corrupt_io)?;
            if !safe_link(&rel, Path::new(&t)) {
                out.rejected.push(raw);
                continue;
            }
            std::os::unix::fs::symlink(&t, &target)?;
        } else {
            let mut w = File::create(&target)?;
            copy_chunked(&mut f, &mut w, progress, cancel)?;
            drop(w);
            set_mode_and_time(&target, mode, mtime);
        }
        out.files += 1;
    }
    // Directory times last, since writing children updates them.
    for (d, m, t) in dir_times.into_iter().rev() {
        set_mode_and_time(&d, m, t);
    }
    Ok(())
}

/// Reports bytes consumed from the (compressed) archive file.
struct Counting<'a, R> {
    inner: R,
    progress: &'a mut dyn FnMut(u64),
    cancel: &'a AtomicBool,
}

impl<R: Read> Read for Counting<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let n = self.inner.read(buf)?;
        (self.progress)(n as u64);
        Ok(n)
    }
}

fn extract_tar(archive: &Path, fmt: Format, stage: &Path, out: &mut Extracted, progress: &mut dyn FnMut(u64), cancel: &AtomicBool) -> Result<(), ArchiveError> {
    let file = Counting { inner: BufReader::new(File::open(archive)?), progress, cancel };
    let reader: Box<dyn Read + '_> = match fmt {
        Format::TarGz => Box::new(flate2::read::GzDecoder::new(file)),
        Format::TarXz => Box::new(xz2::read::XzDecoder::new(file)),
        Format::TarBz2 => Box::new(bzip2::read::BzDecoder::new(file)),
        _ => Box::new(file),
    };
    let mut ar = tar::Archive::new(reader);
    ar.set_preserve_permissions(true);
    ar.set_preserve_mtime(true);
    ar.set_overwrite(true);
    let entries = ar.entries().map_err(corrupt_io)?;
    for entry in entries {
        check(cancel)?;
        let mut entry = entry.map_err(|e| if cancel.load(Ordering::Relaxed) { ArchiveError::Cancelled } else { corrupt_io(e) })?;
        let raw = entry.path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let Some(rel) = safe_rel(&raw) else {
            out.rejected.push(raw);
            continue;
        };
        let et = entry.header().entry_type();
        if et.is_hard_link() || et.is_character_special() || et.is_block_special() || et.is_fifo() {
            out.rejected.push(raw);
            continue;
        }
        if et.is_symlink() {
            let ok = entry.link_name().ok().flatten().is_some_and(|t| safe_link(&rel, &t));
            if !ok {
                out.rejected.push(raw);
                continue;
            }
        }
        // Skip pax/GNU metadata entries.
        if !(et.is_file() || et.is_dir() || et.is_symlink() || et.is_contiguous()) {
            continue;
        }
        let target = stage.join(&rel);
        if let Some(p) = target.parent() {
            fs::create_dir_all(p)?;
        }
        entry.unpack(&target).map_err(|e| if cancel.load(Ordering::Relaxed) { ArchiveError::Cancelled } else { corrupt_io(e) })?;
        if !et.is_dir() {
            out.files += 1;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
