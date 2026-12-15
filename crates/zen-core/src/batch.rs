//! Naming rules for renaming several items at once. Pure: no disk access.

use crate::i18n::{tr, trf};
use std::collections::HashSet;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenameRule {
    /// Replace every `find` in the name (not the extension).
    Replace { find: String, replace: String },
    /// "base 1", "base 2", … keeping each extension.
    Number { base: String, start: u32 },
}

/// Splits `name` into stem and extension (with its dot). Folders and dotfiles have no extension.
fn split(name: &str, is_dir: bool) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if !is_dir && i > 0 => name.split_at(i),
        _ => (name, ""),
    }
}

/// The new file name for each `(path, is_dir)`, in order. An empty find or base leaves names as is.
pub fn new_names(items: &[(PathBuf, bool)], rule: &RenameRule) -> Vec<String> {
    items
        .iter()
        .enumerate()
        .map(|(i, (path, is_dir))| {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let (stem, ext) = split(&name, *is_dir);
            let new = match rule {
                RenameRule::Replace { find, replace } if !find.is_empty() => format!("{}{ext}", stem.replace(find.as_str(), replace)),
                RenameRule::Number { base, start } if !base.is_empty() => {
                    format!("{base} {}{ext}", u64::from(*start) + i as u64)
                }
                _ => return name,
            };
            // The rename trims changed names, so the preview and clash check must see them trimmed.
            if new == name { name } else { new.trim().to_string() }
        })
        .collect()
}

/// Why `names` can't be applied, if they can't. `existing` holds the full paths already in the
/// folder. Names are compared ignoring case, as on a default Mac disk; only the exact paths being
/// renamed are free to reuse.
pub fn check(items: &[(PathBuf, bool)], names: &[String], existing: &HashSet<String>) -> Result<(), String> {
    let key = |p: &std::path::Path| p.to_string_lossy().to_lowercase();
    let sources: HashSet<String> = items.iter().map(|(p, _)| p.to_string_lossy().into_owned()).collect();
    let taken: HashSet<String> = existing.iter().filter(|p| !sources.contains(*p)).map(|p| p.to_lowercase()).collect();
    let mut targets = HashSet::new();
    let mut changes = false;
    for ((path, _), name) in items.iter().zip(names) {
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed == "." || trimmed == ".." || name.contains('/') || name.contains('\0') {
            return Err(trf("\"{0}\" isn't a valid name", &[name]));
        }
        let target = path.with_file_name(name);
        let k = key(&target);
        if taken.contains(&k) || !targets.insert(k) {
            return Err(trf("More than one item would be named \"{0}\"", &[name]));
        }
        changes |= target != *path;
    }
    if changes {
        Ok(())
    } else {
        Err(tr("Nothing would change").into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::path::PathBuf;

    fn items(names: &[&str]) -> Vec<(PathBuf, bool)> {
        names.iter().map(|n| (PathBuf::from("/d").join(n), n.ends_with(".d"))).collect()
    }

    #[test]
    fn replaces_in_the_name_but_not_the_extension() {
        let rule = RenameRule::Replace { find: "jpg".into(), replace: "x".into() };
        assert_eq!(new_names(&items(&["jpg-1.jpg", "a.jpg", ".jpgrc"]), &rule), ["x-1.jpg", "a.jpg", ".xrc"]);
        let empty = RenameRule::Replace { find: String::new(), replace: "x".into() };
        assert_eq!(new_names(&items(&["a.txt"]), &empty), ["a.txt"]);
    }

    #[test]
    fn numbers_from_the_start_value_keeping_extensions() {
        let rule = RenameRule::Number { base: "Trip".into(), start: 9 };
        assert_eq!(new_names(&items(&["a.jpg", "b.png", "folder.d"]), &rule), ["Trip 9.jpg", "Trip 10.png", "Trip 11"]);
    }

    #[test]
    fn rejects_clashes_and_bad_names() {
        let it = items(&["a.txt", "b.txt"]);
        let existing: HashSet<String> = ["a.txt", "b.txt", "taken.txt"].map(|n| format!("/d/{n}")).into_iter().collect();
        let ok = |n: [&str; 2]| check(&it, &n.map(String::from), &existing);
        assert!(ok(["b.txt", "a.txt"]).is_ok(), "swapping names is allowed");
        assert!(ok(["c.txt", "C.txt"]).is_err(), "duplicates, ignoring case");
        assert!(ok(["TAKEN.txt", "c.txt"]).is_err(), "another file has that name");
        assert!(ok(["", "c.txt"]).is_err());
        assert!(ok(["x/y", "c.txt"]).is_err());
        assert!(ok(["a.txt", "b.txt"]).is_err(), "nothing would change");
    }

    #[test]
    fn a_file_differing_only_in_case_from_a_source_is_still_taken() {
        // Possible on a case-sensitive disk: A.txt is not one of the items being renamed.
        let it = items(&["a.txt", "b.txt"]);
        let existing: HashSet<String> = ["a.txt", "A.txt", "b.txt"].map(|n| format!("/d/{n}")).into_iter().collect();
        assert!(check(&it, &["c.txt".into(), "A.txt".into()], &existing).is_err());
    }

    #[test]
    fn new_names_are_trimmed_like_the_rename_itself() {
        let rule = RenameRule::Number { base: " ".into(), start: 1 };
        assert_eq!(new_names(&items(&["a.txt"]), &rule), ["1.txt"]);
        // A name the rule doesn't change keeps its spaces.
        let rule = RenameRule::Replace { find: "zz".into(), replace: "y".into() };
        assert_eq!(new_names(&items(&["spaced "]), &rule), ["spaced "]);
    }
}
