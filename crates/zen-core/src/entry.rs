use crate::i18n::{tr, trf};
use compact_str::CompactString;
use std::fs::Metadata;
use std::os::macos::fs::MetadataExt;
use std::path::Path;
use std::time::SystemTime;

/// BSD `UF_HIDDEN` file flag (set by `chflags hidden`).
const UF_HIDDEN: u32 = 0x8000;

/// Directory extensions macOS presents as single opaque files.
const PACKAGE_EXTS: &[&str] = &[
    "app", "bundle", "framework", "plugin", "kext", "pkg", "mpkg", "rtfd", "photoslibrary",
    "xcodeproj", "xcworkspace", "playground", "musiclibrary", "prefpane", "appex", "qlgenerator",
    "saver", "wdgt", "dSYM", "xcarchive", "pages", "numbers", "key", "band", "logicx", "fcpbundle",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntryKind {
    /// A navigable directory (including symlinks that resolve to a directory).
    Dir,
    /// A regular file (including symlinks that resolve to a file, and broken symlinks).
    File,
    /// A bundle directory shown and opened as a file (e.g. `.app`).
    Package,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EntryFlags {
    pub hidden: bool,
    pub symlink: bool,
    pub broken_link: bool,
    pub read_only: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: CompactString,
    /// Lowercased extension without the dot; empty for folders and extension-less files.
    pub ext: CompactString,
    pub kind: EntryKind,
    /// Size in bytes; 0 for folders.
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
    pub flags: EntryFlags,
}

impl Entry {
    /// Builds an entry for `dir/name`, following symlinks for kind/size but never failing on
    /// broken links.
    pub fn read(dir: &Path, name: &str) -> std::io::Result<Entry> {
        let path = dir.join(name);
        let lmeta = std::fs::symlink_metadata(&path)?;
        let symlink = lmeta.file_type().is_symlink();
        let (meta, broken) = if symlink {
            match std::fs::metadata(&path) {
                Ok(m) => (m, false),
                Err(_) => (lmeta.clone(), true),
            }
        } else {
            (lmeta.clone(), false)
        };
        Ok(Self::from_metadata(name, &meta, &lmeta, symlink, broken))
    }

    fn from_metadata(
        name: &str,
        meta: &Metadata,
        lmeta: &Metadata,
        symlink: bool,
        broken: bool,
    ) -> Entry {
        let raw_ext = Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        let is_dir = !broken && meta.is_dir();
        let kind = if is_dir {
            if PACKAGE_EXTS.iter().any(|p| p.eq_ignore_ascii_case(raw_ext)) {
                EntryKind::Package
            } else {
                EntryKind::Dir
            }
        } else {
            EntryKind::File
        };
        let ext = if kind == EntryKind::Dir {
            CompactString::default()
        } else {
            CompactString::from(raw_ext.to_ascii_lowercase())
        };
        Entry {
            name: CompactString::from(name),
            ext,
            kind,
            size: if kind == EntryKind::File { meta.len() } else { 0 },
            modified: meta.modified().ok(),
            created: meta.created().ok(),
            flags: EntryFlags {
                hidden: name.starts_with('.') || lmeta.st_flags() & UF_HIDDEN != 0,
                symlink,
                broken_link: broken,
                read_only: meta.permissions().readonly(),
            },
        }
    }

    /// True if double-click navigates into this entry.
    pub fn is_navigable(&self) -> bool {
        self.kind == EntryKind::Dir
    }

    /// Windows-Explorer style "Type" column text.
    pub fn type_label(&self) -> String {
        match self.kind {
            EntryKind::Dir => tr("File folder").into(),
            EntryKind::Package if self.ext == "app" => tr("Application").into(),
            EntryKind::Package => trf("{0} Package", &[&self.ext.to_ascii_uppercase()]),
            EntryKind::File => known_type(&self.ext)
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    if self.ext.is_empty() {
                        tr("File").into()
                    } else {
                        trf("{0} File", &[&self.ext.to_ascii_uppercase()])
                    }
                }),
        }
    }

    /// Last path component of `name` (search results store a relative path in `name`).
    pub fn file_name(&self) -> &str {
        self.name.rsplit('/').next().unwrap_or(&self.name)
    }

    /// Name shown in the UI, optionally without its extension.
    pub fn display_name(&self, show_extensions: bool) -> &str {
        let name = self.file_name();
        if show_extensions || self.kind == EntryKind::Dir || self.ext.is_empty() {
            return name;
        }
        let cut = name.len().saturating_sub(self.ext.len() + 1);
        if cut == 0 {
            name
        } else {
            &name[..cut]
        }
    }
}

fn known_type(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "txt" => tr("Text Document"),
        "md" => tr("Markdown Document"),
        "pdf" => tr("PDF Document"),
        "jpg" | "jpeg" => tr("JPEG Image"),
        "png" => tr("PNG Image"),
        "gif" => tr("GIF Image"),
        "heic" => tr("HEIC Image"),
        "svg" => tr("SVG Image"),
        "webp" => tr("WebP Image"),
        "mp3" => tr("MP3 Audio"),
        "wav" => tr("WAV Audio"),
        "m4a" => tr("M4A Audio"),
        "mp4" => tr("MP4 Video"),
        "mov" => tr("QuickTime Movie"),
        "mkv" => tr("MKV Video"),
        "zip" => tr("Compressed (zipped) Folder"),
        "dmg" => tr("Disk Image"),
        "iso" => tr("Disc Image"),
        "doc" | "docx" => tr("Word Document"),
        "xls" | "xlsx" => tr("Excel Worksheet"),
        "ppt" | "pptx" => tr("PowerPoint Presentation"),
        "csv" => tr("CSV File"),
        "json" => tr("JSON File"),
        "html" | "htm" => tr("HTML Document"),
        "rs" => tr("Rust Source File"),
        "c" => tr("C Source File"),
        "h" => tr("C Header File"),
        "py" => tr("Python File"),
        "js" => tr("JavaScript File"),
        "ts" => tr("TypeScript File"),
        "sh" => tr("Shell Script"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn reads_file_dir_package_and_links() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        fs::write(d.join("a.TXT"), b"hello").unwrap();
        fs::create_dir(d.join("folder")).unwrap();
        fs::create_dir(d.join("Thing.app")).unwrap();
        std::os::unix::fs::symlink(d.join("folder"), d.join("link")).unwrap();
        std::os::unix::fs::symlink(d.join("missing"), d.join("broken")).unwrap();
        fs::write(d.join(".secret"), b"").unwrap();

        let f = Entry::read(d, "a.TXT").unwrap();
        assert_eq!(f.kind, EntryKind::File);
        assert_eq!(f.ext, "txt");
        assert_eq!(f.size, 5);
        assert_eq!(f.type_label(), "Text Document");
        assert_eq!(f.display_name(false), "a");

        let dir = Entry::read(d, "folder").unwrap();
        assert_eq!(dir.kind, EntryKind::Dir);
        assert_eq!(dir.type_label(), "File folder");

        let app = Entry::read(d, "Thing.app").unwrap();
        assert_eq!(app.kind, EntryKind::Package);
        assert_eq!(app.type_label(), "Application");

        let link = Entry::read(d, "link").unwrap();
        assert_eq!(link.kind, EntryKind::Dir);
        assert!(link.flags.symlink);

        let broken = Entry::read(d, "broken").unwrap();
        assert_eq!(broken.kind, EntryKind::File);
        assert!(broken.flags.broken_link);

        assert!(Entry::read(d, ".secret").unwrap().flags.hidden);
    }

    #[test]
    fn dotfile_display_name_keeps_name() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join(".env"), b"").unwrap();
        let e = Entry::read(t.path(), ".env").unwrap();
        assert_eq!(e.display_name(false), ".env");
    }
}
