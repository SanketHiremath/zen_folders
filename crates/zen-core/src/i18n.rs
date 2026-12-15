//! Interface translations. The English text is the key; `i18n.txt` holds one line per string:
//! `English|中文|日本語|Deutsch`, with `{0}`, `{1}` for values and `\n` for a line break.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    En,
    /// Simplified Chinese.
    Zh,
    Ja,
    De,
}

impl Lang {
    /// The closest supported language for a macOS language id such as `zh-Hans-CN`.
    pub fn from_id(id: &str) -> Lang {
        let mut parts = id.split(['-', '_']);
        match parts.next().unwrap_or("") {
            "zh" => {
                // Only Simplified Chinese is translated. A script tag decides; without one the
                // Traditional-script regions mean Traditional.
                let rest: Vec<&str> = parts.collect();
                let traditional = rest.contains(&"Hant") || (!rest.contains(&"Hans") && rest.iter().any(|r| matches!(*r, "TW" | "HK" | "MO")));
                if traditional { Lang::En } else { Lang::Zh }
            }
            "ja" => Lang::Ja,
            "de" => Lang::De,
            _ => Lang::En,
        }
    }

    fn from_u8(v: u8) -> Lang {
        [Lang::En, Lang::Zh, Lang::Ja, Lang::De].get(v as usize).copied().unwrap_or_default()
    }
}

static GLOBAL: AtomicU8 = AtomicU8::new(0);
thread_local!(static THREAD: Cell<Option<Lang>> = const { Cell::new(None) });

pub fn set_language(lang: Lang) {
    GLOBAL.store(lang as u8, Ordering::Relaxed);
}

/// Overrides the language on this thread only, so parallel tests don't affect each other.
pub fn set_thread_language(lang: Option<Lang>) {
    THREAD.with(|t| t.set(lang));
}

pub fn language() -> Lang {
    THREAD.with(Cell::get).unwrap_or_else(|| Lang::from_u8(GLOBAL.load(Ordering::Relaxed)))
}

const CATALOG: &str = include_str!("i18n.txt");

fn catalog() -> &'static HashMap<&'static str, [String; 3]> {
    static MAP: OnceLock<HashMap<&'static str, [String; 3]>> = OnceLock::new();
    MAP.get_or_init(|| {
        CATALOG
            .lines()
            .filter_map(|line| {
                let mut f = line.split('|');
                let key = f.next()?;
                let mut next = || f.next().map(|s| s.replace("\\n", "\n"));
                Some((key, [next()?, next()?, next()?]))
            })
            .collect()
    })
}

/// `english` in the current language (unchanged if there's no translation).
pub fn tr(english: &'static str) -> &'static str {
    let column = match language() {
        Lang::En => return english,
        Lang::Zh => 0,
        Lang::Ja => 1,
        Lang::De => 2,
    };
    // Keys in the catalog write line breaks as `\n`.
    let found = if english.contains('\n') { catalog().get(english.replace('\n', "\\n").as_str()) } else { catalog().get(english) };
    found.map(|t| t[column].as_str()).unwrap_or(english)
}

/// [`tr`], then fills `{0}`, `{1}`, … from `args`.
pub fn trf(english: &'static str, args: &[&dyn std::fmt::Display]) -> String {
    let template = tr(english);
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        // Only `{digit}` is a placeholder; values are inserted once, never re-expanded.
        let index = rest.as_bytes().get(1).filter(|b| b.is_ascii_digit()).map(|b| (b - b'0') as usize);
        match index.filter(|_| rest.as_bytes().get(2) == Some(&b'}')).and_then(|i| args.get(i)) {
            Some(value) => {
                out.push_str(&value.to_string());
                rest = &rest[3..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Picks the singular or plural English key for `n` (`{0}` is the number).
pub fn trn(n: u64, one: &'static str, many: &'static str) -> String {
    trf(if n == 1 { one } else { many }, &[&crate::format::group_thousands(n)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn placeholders(s: &str) -> Vec<String> {
        let mut v: Vec<String> = (0..10).map(|i| format!("{{{i}}}")).filter(|p| s.contains(p.as_str())).collect();
        v.sort();
        v
    }

    #[test]
    fn traditional_chinese_is_not_shown_simplified() {
        for id in ["zh-Hant-TW", "zh-Hant-HK", "zh-TW", "zh-HK", "zh-MO", "zh_Hant"] {
            assert_eq!(Lang::from_id(id), Lang::En, "{id}");
        }
        for id in ["zh", "zh-Hans-CN", "zh-Hans-HK", "zh-CN", "zh-SG"] {
            assert_eq!(Lang::from_id(id), Lang::Zh, "{id}");
        }
    }

    #[test]
    fn every_line_is_complete_with_matching_placeholders() {
        let mut seen = std::collections::HashSet::new();
        for line in CATALOG.lines() {
            let f: Vec<&str> = line.split('|').collect();
            assert_eq!(f.len(), 4, "{line}");
            assert!(f.iter().all(|s| !s.is_empty()), "{line}");
            assert!(seen.insert(f[0]), "duplicate: {}", f[0]);
            for t in &f[1..] {
                assert_eq!(placeholders(t), placeholders(f[0]), "{line}");
            }
        }
    }

    /// Every literal passed to `tr`, `trf` or `trn` anywhere in the workspace has a translation.
    #[test]
    fn every_string_used_in_the_code_is_translated() {
        fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") && !p.ends_with("i18n.rs") {
                    out.push(p);
                }
            }
        }
        let mut files = Vec::new();
        walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join(".."), &mut files);
        let mut missing = Vec::new();
        for file in files {
            let src = std::fs::read_to_string(&file).unwrap();
            for marker in ["tr(", "trf(", "trn("] {
                for (at, _) in src.match_indices(marker) {
                    // Skip other identifiers ending the same way, such as `from_str(`.
                    if src[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                        continue;
                    }
                    let mut call = &src[at + marker.len()..];
                    // `trn(count, "one", "many")`: skip the count.
                    if marker == "trn(" {
                        call = call.find('"').map_or("", |i| &call[i..]);
                    }
                    let keys = if marker == "trn(" { 2 } else { 1 };
                    for _ in 0..keys {
                        let t = call.trim_start_matches([' ', '\n', ',']);
                        let Some(body) = t.strip_prefix('"') else { break };
                        let mut end = 0;
                        let b = body.as_bytes();
                        while end < b.len() && b[end] != b'"' {
                            end += if b[end] == b'\\' { 2 } else { 1 };
                        }
                        let key = body[..end].replace("\\\"", "\"").replace("\\\\", "\\");
                        if !catalog().contains_key(key.as_str()) {
                            missing.push(format!("{}: {key}", file.display()));
                        }
                        call = &body[end + 1..];
                    }
                }
            }
        }
        assert!(missing.is_empty(), "untranslated:\n{}", missing.join("\n"));
    }

    #[test]
    fn translates_formats_and_falls_back() {
        set_thread_language(Some(Lang::De));
        assert_eq!(tr("Copy"), "Kopieren");
        assert_eq!(trf("Copying {0} to {1}", &[&"{1}", &"B"]), "{1} wird nach B kopiert");
        assert_eq!(tr("not in the catalog"), "not in the catalog");
        set_thread_language(Some(Lang::Zh));
        assert_eq!(trn(2, "{0} item", "{0} items"), "2 个项目");
        set_thread_language(None);
        assert_eq!(Lang::from_id("ja-JP"), Lang::Ja);
        assert_eq!(Lang::from_id("fr-FR"), Lang::En);
    }
}
