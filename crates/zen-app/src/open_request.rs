//! Turning "open these in Zen" requests (Services, Open With, `open -a`, argv, `zen://` links)
//! into tabs: one per folder, with requested files selected.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenTarget {
    pub folder: PathBuf,
    /// Files to select inside `folder` (empty when a folder itself was requested).
    pub select: Vec<PathBuf>,
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hexval = |c: u8| (c as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hexval(b[i + 1]), hexval(b[i + 2])) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Accepts `file://` URLs, `zen://open?path=…` links and plain paths (argv). Anything else is
/// ignored. `~` is expanded.
pub fn parse(inputs: &[String]) -> Vec<PathBuf> {
    inputs
        .iter()
        .filter_map(|s| {
            let s = s.trim();
            if let Some(rest) = s.strip_prefix("file://") {
                let rest = rest.strip_prefix("localhost").unwrap_or(rest);
                return Some(PathBuf::from(percent_decode(rest)));
            }
            if let Some(rest) = s.strip_prefix("zen://") {
                let (_, query) = rest.split_once('?')?;
                let path = query.split('&').find_map(|kv| kv.strip_prefix("path="))?;
                return Some(zen_core::paths::expand_tilde(&percent_decode(path)));
            }
            if s.starts_with('/') || s.starts_with('~') {
                return Some(zen_core::paths::expand_tilde(s));
            }
            None
        })
        .map(|p| zen_core::paths::normalize(&p))
        .collect()
}

/// Groups paths into tabs: folders open as themselves; files open their parent folder with all
/// sibling files from the request selected. Order of first appearance is kept.
pub fn group(paths: &[PathBuf]) -> Vec<OpenTarget> {
    let mut out: Vec<OpenTarget> = Vec::new();
    for p in paths {
        let is_dir = std::fs::metadata(p).is_ok_and(|m| m.is_dir()) && !is_package(p);
        let (folder, file) = if is_dir {
            (p.clone(), None)
        } else {
            (p.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("/")), Some(p.clone()))
        };
        match out.iter_mut().find(|t| t.folder == folder) {
            Some(t) => t.select.extend(file),
            None => out.push(OpenTarget { folder, select: file.into_iter().collect() }),
        }
    }
    out
}

/// App bundles and other packages are "files" for opening purposes (select, don't enter).
fn is_package(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "app" | "bundle" | "framework" | "pkg"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_input_forms() {
        let got = parse(&[
            "file:///Users/me/My%20Docs/".into(),
            "file://localhost/tmp/a.txt".into(),
            "zen://open?path=%2FUsers%2Fme%2FProjects".into(),
            "zen://open?foo=1&path=~/Desktop".into(),
            "/usr/../usr/bin".into(),
            "https://example.com".into(),
            "zen://evil?cmd=rm".into(),
            "relative/path".into(),
        ]);
        assert_eq!(
            got,
            vec![
                PathBuf::from("/Users/me/My Docs"),
                PathBuf::from("/tmp/a.txt"),
                PathBuf::from("/Users/me/Projects"),
                zen_core::paths::home().join("Desktop"),
                PathBuf::from("/usr/bin"),
            ]
        );
    }

    #[test]
    fn groups_files_by_folder() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        std::fs::create_dir(d.join("sub")).unwrap();
        std::fs::create_dir(d.join("Tool.app")).unwrap();
        for f in ["a.txt", "b.txt", "sub/c.txt"] {
            std::fs::write(d.join(f), b"").unwrap();
        }
        let g = group(&[d.join("a.txt"), d.join("sub"), d.join("b.txt"), d.join("sub/c.txt"), d.join("Tool.app")]);
        assert_eq!(
            g,
            vec![
                OpenTarget { folder: d.to_path_buf(), select: vec![d.join("a.txt"), d.join("b.txt"), d.join("Tool.app")] },
                OpenTarget { folder: d.join("sub"), select: vec![d.join("sub/c.txt")] },
            ]
        );
    }
}
