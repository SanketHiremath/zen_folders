use std::io::Read;
use std::path::Path;
use zen_core::{Entry, EntryKind};

pub const MAX_BYTES: usize = 256 * 1024;
pub const MAX_LINES: usize = 200;
pub const MAX_LINE_CHARS: usize = 2_000;
const SNIFF_BYTES: usize = 8 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PreviewKind {
    Text,
    Thumbnail,
    Folder,
    Unsupported,
}

#[derive(Debug, thiserror::Error)]
pub enum PreviewError {
    #[error("binary file")]
    Binary,
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextPreview {
    pub lines: Vec<String>,
    /// More content exists than was loaded (lines, bytes or line length).
    pub truncated: bool,
    /// Lowercased extension (or file name for extension-less files) for syntax lookup.
    pub ext_hint: String,
}

/// Extensions that are always text (no sniff needed).
const TEXT_EXTS: &[&str] = &[
    "txt", "md", "markdown", "rst", "log", "csv", "tsv", "json", "jsonc", "yaml", "yml", "toml",
    "ini", "cfg", "conf", "xml", "html", "htm", "css", "scss", "js", "mjs", "cjs", "ts", "tsx",
    "jsx", "rs", "c", "h", "cc", "cpp", "cxx", "hpp", "hh", "m", "mm", "swift", "py", "rb", "go",
    "java", "kt", "kts", "cs", "php", "pl", "lua", "sh", "bash", "zsh", "fish", "ps1", "sql",
    "r", "dart", "scala", "hs", "ex", "exs", "erl", "clj", "vim", "diff", "patch", "cmake",
    "mk", "dts", "dtsi", "overlay", "ld", "s", "asm", "v", "sv", "vhd", "tex", "bib", "gradle",
    "properties", "env", "gitignore", "dockerignore", "editorconfig", "lock", "svg", "plist",
    "conf", "service", "proto", "graphql", "gql", "nix", "zig", "elm", "ml", "mli", "fs", "jl",
];

/// Extensions that are never worth sniffing as text.
const BINARY_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "heic", "heif", "webp", "tif", "tiff", "bmp", "raw", "cr2",
    "cr3", "nef", "arw", "dng", "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "pages",
    "numbers", "key", "mp3", "m4a", "wav", "aiff", "flac", "mp4", "mov", "m4v", "mkv", "avi",
    "zip", "gz", "tgz", "xz", "7z", "rar", "dmg", "iso", "bin", "elf", "hex", "o", "a",
    "dylib", "so", "exe", "ttf", "otf", "woff", "woff2", "psd", "ai", "sketch", "usdz", "stl",
];

fn ext_hint(path: &Path) -> String {
    match path.extension().and_then(|e| e.to_str()) {
        Some(e) => e.to_ascii_lowercase(),
        None => path
            .file_name()
            .map(|n| n.to_string_lossy().trim_start_matches('.').to_ascii_lowercase())
            .unwrap_or_default(),
    }
}

/// Decides how `path` (described by `entry`) should be previewed. May read up to 8 KB.
pub fn classify(path: &Path, entry: &Entry) -> PreviewKind {
    match entry.kind {
        EntryKind::Dir => return PreviewKind::Folder,
        EntryKind::Package => return PreviewKind::Thumbnail,
        EntryKind::File => {}
    }
    if entry.flags.broken_link {
        return PreviewKind::Unsupported;
    }
    let hint = ext_hint(path);
    if TEXT_EXTS.contains(&hint.as_str()) {
        return PreviewKind::Text;
    }
    if BINARY_EXTS.contains(&hint.as_str()) || entry.size == 0 {
        return PreviewKind::Thumbnail;
    }
    match sniff(path) {
        Ok(true) => PreviewKind::Text,
        Ok(false) => PreviewKind::Thumbnail,
        Err(_) => PreviewKind::Unsupported,
    }
}

fn sniff(path: &Path) -> std::io::Result<bool> {
    let mut buf = vec![0u8; SNIFF_BYTES];
    let mut f = std::fs::File::open(path)?;
    let n = read_up_to(&mut f, &mut buf)?;
    Ok(looks_like_text(&buf[..n]))
}

fn read_up_to(f: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// No NUL bytes and valid UTF-8, tolerating a code point cut off at the end of the buffer.
fn looks_like_text(b: &[u8]) -> bool {
    if b.contains(&0) {
        return false;
    }
    match std::str::from_utf8(b) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none(),
    }
}

/// Loads at most `MAX_BYTES` / `MAX_LINES`, clipping lines to `MAX_LINE_CHARS`.
pub fn load_text(path: &Path) -> Result<TextPreview, PreviewError> {
    let mut f = std::fs::File::open(path)?;
    let total = f.metadata().map(|m| m.len()).unwrap_or(0);
    let mut buf = vec![0u8; MAX_BYTES];
    let n = read_up_to(&mut f, &mut buf)?;
    buf.truncate(n);
    if buf.contains(&0) {
        return Err(PreviewError::Binary);
    }
    let mut truncated = (n as u64) < total;
    let text = String::from_utf8_lossy(&buf);
    let mut lines = Vec::new();
    for line in text.lines() {
        if lines.len() == MAX_LINES {
            truncated = true;
            break;
        }
        let line = line.trim_end_matches('\r');
        if line.chars().count() > MAX_LINE_CHARS {
            truncated = true;
            lines.push(line.chars().take(MAX_LINE_CHARS).collect::<String>() + "…");
        } else {
            lines.push(line.replace('\t', "    "));
        }
    }
    Ok(TextPreview { lines, truncated, ext_hint: ext_hint(path) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn entry_for(p: &Path) -> Entry {
        Entry::read(p.parent().unwrap(), p.file_name().unwrap().to_str().unwrap()).unwrap()
    }

    #[test]
    fn classification() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        let cases: &[(&str, &[u8], PreviewKind)] = &[
            ("main.c", b"int main(){}", PreviewKind::Text),
            ("Makefile", b"all:\n\tcc main.c\n", PreviewKind::Text),
            ("Kconfig", b"config FOO\n\tbool \"foo\"\n", PreviewKind::Text),
            ("photo.jpg", b"\xff\xd8\xff\xe0", PreviewKind::Thumbnail),
            ("blob", b"\x7fELF\x00\x01\x02", PreviewKind::Thumbnail),
            ("utf8-name", "héllo wörld ✓".as_bytes(), PreviewKind::Text),
            ("latin1", b"caf\xe9 cr\xe8me", PreviewKind::Thumbnail),
        ];
        for (name, bytes, want) in cases {
            let p = d.join(name);
            fs::write(&p, bytes).unwrap();
            assert_eq!(classify(&p, &entry_for(&p)), *want, "{name}");
        }
        fs::create_dir(d.join("dir")).unwrap();
        assert_eq!(classify(&d.join("dir"), &entry_for(&d.join("dir"))), PreviewKind::Folder);
    }

    #[test]
    fn truncated_utf8_at_sniff_boundary_is_text() {
        let mut s = "a".repeat(SNIFF_BYTES - 1).into_bytes();
        s.extend_from_slice("é".as_bytes()); // 2 bytes: cut in half by the 8 KB window
        assert!(looks_like_text(&s[..SNIFF_BYTES]));
    }

    #[test]
    fn limits() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("big.txt");
        let body: String = (0..1000).map(|i| format!("line {i}\n")).collect();
        fs::write(&p, &body).unwrap();
        let tp = load_text(&p).unwrap();
        assert_eq!(tp.lines.len(), MAX_LINES);
        assert!(tp.truncated);
        assert_eq!(tp.lines[0], "line 0");

        let p = t.path().join("min.json");
        fs::write(&p, "x".repeat(10_000)).unwrap();
        let tp = load_text(&p).unwrap();
        assert_eq!(tp.lines.len(), 1);
        assert_eq!(tp.lines[0].chars().count(), MAX_LINE_CHARS + 1);
        assert!(tp.truncated);

        let p = t.path().join("huge.log");
        fs::write(&p, "y\n".repeat(MAX_BYTES)).unwrap();
        assert!(load_text(&p).unwrap().truncated);

        let p = t.path().join("small.rs");
        fs::write(&p, "fn main() {\r\n\tprintln!();\r\n}\r\n").unwrap();
        let tp = load_text(&p).unwrap();
        assert!(!tp.truncated);
        assert_eq!(tp.lines, vec!["fn main() {", "    println!();", "}"]);
        assert_eq!(tp.ext_hint, "rs");
    }

    #[test]
    fn binary_detected_late() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("weird.txt");
        let mut b = "text\n".repeat(3000).into_bytes();
        b.push(0);
        fs::write(&p, b).unwrap();
        assert!(matches!(load_text(&p), Err(PreviewError::Binary)));
    }
}
