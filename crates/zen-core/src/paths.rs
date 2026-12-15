use std::path::{Component, Path, PathBuf};

pub fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

/// Expands a leading `~` to the home directory.
pub fn expand_tilde(input: &str) -> PathBuf {
    if input == "~" {
        return home();
    }
    if let Some(rest) = input.strip_prefix("~/") {
        return home().join(rest);
    }
    PathBuf::from(input)
}

/// Resolves text typed in the address bar: trims, expands `~`, makes relative paths relative to
/// `cwd`, and normalizes `.`/`..` lexically.
pub fn parse_user_path(input: &str, cwd: &Path) -> PathBuf {
    let p = expand_tilde(input.trim());
    let abs = if p.is_absolute() { p } else { cwd.join(p) };
    normalize(&abs)
}

pub fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push("/");
    }
    out
}

/// Human name for a path's last component. Volume roots under `/Volumes` use the volume name;
/// `/` is shown as `root_label`.
pub fn display_name(p: &Path, root_label: &str) -> String {
    if p == Path::new("/") {
        return root_label.to_string();
    }
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.to_string_lossy().into_owned())
}

/// Breadcrumb segments from root to `p`. A path inside `/Volumes/<name>` starts at that volume;
/// a path inside the home directory starts at the home folder.
pub fn breadcrumbs(p: &Path, root_label: &str) -> Vec<(String, PathBuf)> {
    let home = home();
    let (base, base_label): (PathBuf, String) =
        if let Ok(rest) = p.strip_prefix("/Volumes") {
            match rest.components().next() {
                Some(Component::Normal(v)) => {
                    (PathBuf::from("/Volumes").join(v), v.to_string_lossy().into_owned())
                }
                _ => (PathBuf::from("/Volumes"), "Volumes".into()),
            }
        } else if p.starts_with(&home) && home != Path::new("/") {
            (home.clone(), display_name(&home, root_label))
        } else {
            (PathBuf::from("/"), root_label.into())
        };
    let mut out = vec![(base_label, base.clone())];
    if let Ok(rest) = p.strip_prefix(&base) {
        let mut acc = base;
        for c in rest.components() {
            acc.push(c.as_os_str());
            out.push((c.as_os_str().to_string_lossy().into_owned(), acc.clone()));
        }
    }
    out
}

/// Returns a non-existing path in `dir` derived from `name`, Explorer style:
/// `file.txt` → `file (2).txt`, `file (3).txt`, ...
pub fn unique_name(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() && candidate.symlink_metadata().is_err() {
        return candidate;
    }
    let p = Path::new(name);
    let (stem, ext) = match (p.file_stem(), p.extension()) {
        (Some(s), Some(e)) => (s.to_string_lossy().into_owned(), format!(".{}", e.to_string_lossy())),
        _ => (name.to_string(), String::new()),
    };
    (2..)
        .map(|i| dir.join(format!("{stem} ({i}){ext}")))
        .find(|c| c.symlink_metadata().is_err())
        .unwrap_or(candidate)
}

/// Cloud-storage folders that exist under `home`: iCloud Drive plus the providers that macOS
/// File Provider apps (Google Drive, Dropbox, OneDrive, Box…) mount in `~/Library/CloudStorage`.
/// Returns `(label, folder)` pairs. Reads the disk, so call it off the render path.
pub fn cloud_locations(home: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let icloud = home.join("Library/Mobile Documents/com~apple~CloudDocs");
    if icloud.is_dir() {
        out.push(("iCloud Drive".to_string(), icloud));
    }
    let mut found: Vec<(String, PathBuf)> = std::fs::read_dir(home.join("Library/CloudStorage"))
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_dir())
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    cloud_label(&name).map(|l| (l, e.path()))
                })
                .collect()
        })
        .unwrap_or_default();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    out.extend(found);
    out
}

/// Friendly label for a `~/Library/CloudStorage` folder name such as
/// `GoogleDrive-me@example.com` or `OneDrive-Personal`.
fn cloud_label(folder: &str) -> Option<String> {
    if folder.starts_with('.') {
        return None;
    }
    let (provider, account) = match folder.split_once('-') {
        Some((p, a)) => (p, a),
        None => (folder, ""),
    };
    let nice = match provider {
        "GoogleDrive" => "Google Drive",
        "OneDrive" => "OneDrive",
        "Dropbox" => "Dropbox",
        "Box" => "Box",
        other => other,
    };
    // Dropbox/Box repeat the provider as the account; only show real account names.
    let show_account = !account.is_empty() && account != provider && account != "Box";
    Some(if show_account { format!("{nice} ({account})") } else { nice.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_cloud_folders() {
        let t = tempfile::tempdir().unwrap();
        let cs = t.path().join("Library/CloudStorage");
        std::fs::create_dir_all(cs.join("GoogleDrive-me@example.com")).unwrap();
        std::fs::create_dir_all(cs.join("Dropbox")).unwrap();
        std::fs::create_dir_all(cs.join("OneDrive-Personal")).unwrap();
        std::fs::write(cs.join("stray-file"), b"").unwrap();
        std::fs::create_dir_all(t.path().join("Library/Mobile Documents/com~apple~CloudDocs")).unwrap();
        let labels: Vec<_> = cloud_locations(t.path()).into_iter().map(|x| x.0).collect();
        assert_eq!(labels, ["iCloud Drive", "Dropbox", "Google Drive (me@example.com)", "OneDrive (Personal)"]);
        assert!(cloud_locations(&t.path().join("none")).is_empty());
    }

    #[test]
    fn parses_paths() {
        let cwd = Path::new("/Users/x/Docs");
        assert_eq!(parse_user_path("../Pics/./a", cwd), PathBuf::from("/Users/x/Pics/a"));
        assert_eq!(parse_user_path("  /tmp  ", cwd), PathBuf::from("/tmp"));
        assert_eq!(parse_user_path("~", cwd), home());
        assert_eq!(parse_user_path("/..", cwd), PathBuf::from("/"));
    }

    #[test]
    fn crumbs_for_volume_and_root() {
        let c = breadcrumbs(Path::new("/Volumes/SANDISK/photos/2024"), "Macintosh HD");
        let labels: Vec<_> = c.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(labels, ["SANDISK", "photos", "2024"]);
        assert_eq!(c[2].1, PathBuf::from("/Volumes/SANDISK/photos/2024"));

        let c = breadcrumbs(Path::new("/usr/bin"), "Macintosh HD");
        let labels: Vec<_> = c.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(labels, ["Macintosh HD", "usr", "bin"]);
    }

    #[test]
    fn unique_names() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(unique_name(t.path(), "a.txt"), t.path().join("a.txt"));
        std::fs::write(t.path().join("a.txt"), b"").unwrap();
        assert_eq!(unique_name(t.path(), "a.txt"), t.path().join("a (2).txt"));
        std::fs::write(t.path().join("a (2).txt"), b"").unwrap();
        assert_eq!(unique_name(t.path(), "a.txt"), t.path().join("a (3).txt"));
        std::fs::create_dir(t.path().join("New folder")).unwrap();
        assert_eq!(unique_name(t.path(), "New folder"), t.path().join("New folder (2)"));
    }
}
