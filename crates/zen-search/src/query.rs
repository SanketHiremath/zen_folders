use zen_core::i18n::tr;
use chrono::NaiveDate;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Image,
    Video,
    Audio,
    Document,
    Code,
    Archive,
    Folder,
}

impl Kind {
    pub const ALL: [Kind; 7] = [Kind::Image, Kind::Video, Kind::Audio, Kind::Document, Kind::Code, Kind::Archive, Kind::Folder];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Image => "image",
            Kind::Video => "video",
            Kind::Audio => "audio",
            Kind::Document => "document",
            Kind::Code => "code",
            Kind::Archive => "archive",
            Kind::Folder => "folder",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Image => tr("Picture"),
            Kind::Video => tr("Video"),
            Kind::Audio => tr("Music"),
            Kind::Document => tr("Document"),
            Kind::Code => tr("Code"),
            Kind::Archive => tr("Archive"),
            Kind::Folder => tr("Folder"),
        }
    }

    pub fn from_name(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name().eq_ignore_ascii_case(s))
    }

    /// Extensions belonging to the kind (empty for `Folder`).
    pub fn exts(self) -> &'static [&'static str] {
        match self {
            Kind::Image => &["png", "jpg", "jpeg", "gif", "heic", "heif", "webp", "tif", "tiff", "bmp", "svg", "raw", "cr2", "cr3", "nef", "arw", "dng", "psd", "ico", "icns"],
            Kind::Video => &["mp4", "mov", "m4v", "mkv", "avi", "webm", "wmv", "flv", "mpg", "mpeg", "3gp"],
            Kind::Audio => &["mp3", "m4a", "wav", "aiff", "aif", "flac", "aac", "ogg", "opus", "wma", "alac"],
            Kind::Document => &["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "pages", "numbers", "key", "txt", "rtf", "md", "odt", "ods", "odp", "csv", "epub"],
            Kind::Code => &["c", "h", "cc", "cpp", "hpp", "rs", "py", "js", "ts", "tsx", "jsx", "go", "java", "kt", "swift", "m", "mm", "rb", "sh", "zsh", "json", "yaml", "yml", "toml", "xml", "html", "css", "scss", "cmake", "mk", "dts", "dtsi", "overlay", "ld", "s", "asm", "lua", "sql", "php", "cs"],
            Kind::Archive => &["zip", "gz", "tgz", "tar", "xz", "bz2", "7z", "rar", "dmg", "iso", "pkg", "zst"],
            Kind::Folder => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeFilter {
    Gt(u64),
    Ge(u64),
    Lt(u64),
    Le(u64),
    Empty,
    Small,
    Large,
    Huge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateFilter {
    Today,
    ThisWeek,
    ThisMonth,
    ThisYear,
    After(NaiveDate),
    Before(NaiveDate),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Token {
    key: Option<String>,
    value: String,
}

/// A parsed search box. Keeps the original tokens so menu edits preserve the user's text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    tokens: Vec<Token>,
    /// Lowercased free-text terms; all must match the file name.
    pub terms: Vec<String>,
    pub content: Option<String>,
    pub kinds: Vec<Kind>,
    pub exts: Vec<String>,
    pub size: Option<SizeFilter>,
    pub modified: Option<DateFilter>,
    pub include_ignored: bool,
    /// Finder tags; all must be present (case-insensitive).
    pub tags: Vec<String>,
    /// Tokens whose values couldn't be parsed (shown underlined; otherwise ignored).
    pub warnings: Vec<String>,
}

const KEYS: &[&str] = &["content", "kind", "ext", "size", "modified", "ignored", "tag"];

fn tokenize(input: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut chars = input.chars().peekable();
    while chars.peek().is_some() {
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        if chars.peek().is_none() {
            break;
        }
        let mut word = String::new();
        let mut quoted = false;
        while let Some(&c) = chars.peek() {
            if c == '\\' {
                chars.next();
                match chars.peek().copied() {
                    Some(n @ ('"' | '\\')) => {
                        chars.next();
                        word.push(n);
                    }
                    _ => word.push('\\'),
                }
                continue;
            }
            if c == '"' {
                quoted = !quoted;
                chars.next();
                continue;
            }
            if c.is_whitespace() && !quoted {
                break;
            }
            word.push(c);
            chars.next();
        }
        if word.is_empty() {
            continue;
        }
        let tok = match word.split_once(':') {
            Some((k, v)) if KEYS.contains(&k.to_ascii_lowercase().as_str()) => {
                Token { key: Some(k.to_ascii_lowercase()), value: v.to_string() }
            }
            _ => Token { key: None, value: word },
        };
        out.push(tok);
    }
    out
}

fn parse_bytes(s: &str) -> Option<u64> {
    let s = s.trim().to_ascii_lowercase();
    let split = s.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let n: f64 = num.parse().ok()?;
    let mult = match unit.trim() {
        "" | "b" => 1.0,
        "k" | "kb" => 1024.0,
        "m" | "mb" => 1024.0 * 1024.0,
        "g" | "gb" => 1024.0 * 1024.0 * 1024.0,
        "t" | "tb" => 1024.0f64.powi(4),
        _ => return None,
    };
    Some((n * mult) as u64)
}

fn parse_size(v: &str) -> Option<SizeFilter> {
    let v = v.trim();
    Some(match v.to_ascii_lowercase().as_str() {
        "empty" => SizeFilter::Empty,
        "small" => SizeFilter::Small,
        "large" => SizeFilter::Large,
        "huge" => SizeFilter::Huge,
        _ => {
            if let Some(r) = v.strip_prefix(">=") {
                SizeFilter::Ge(parse_bytes(r)?)
            } else if let Some(r) = v.strip_prefix("<=") {
                SizeFilter::Le(parse_bytes(r)?)
            } else if let Some(r) = v.strip_prefix('>') {
                SizeFilter::Gt(parse_bytes(r)?)
            } else {
                SizeFilter::Lt(parse_bytes(v.strip_prefix('<')?)?)
            }
        }
    })
}

fn parse_date(v: &str) -> Option<DateFilter> {
    let d = |s: &str| NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok();
    Some(match v.trim().to_ascii_lowercase().as_str() {
        "today" => DateFilter::Today,
        "thisweek" => DateFilter::ThisWeek,
        "thismonth" => DateFilter::ThisMonth,
        "thisyear" => DateFilter::ThisYear,
        s => {
            if let Some(r) = s.strip_prefix('>') {
                DateFilter::After(d(r)?)
            } else {
                DateFilter::Before(d(s.strip_prefix('<')?)?)
            }
        }
    })
}

impl Query {
    pub fn parse(input: &str) -> Query {
        let mut q = Query { tokens: tokenize(input), ..Default::default() };
        q.derive();
        q
    }

    fn derive(&mut self) {
        let tokens = std::mem::take(&mut self.tokens);
        *self = Query::default();
        for t in &tokens {
            let v = t.value.trim();
            match t.key.as_deref() {
                None => self.terms.push(v.to_lowercase()),
                Some("content") if !v.is_empty() => self.content = Some(v.to_string()),
                Some("kind") => {
                    for part in v.split(',') {
                        match Kind::from_name(part) {
                            Some(k) if !self.kinds.contains(&k) => self.kinds.push(k),
                            Some(_) => {}
                            None => self.warnings.push(format!("kind:{v}")),
                        }
                    }
                }
                Some("ext") => self.exts.extend(
                    v.split(',').map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase()).filter(|e| !e.is_empty()),
                ),
                Some("size") => match parse_size(v) {
                    Some(s) => self.size = Some(s),
                    None => self.warnings.push(format!("size:{v}")),
                },
                Some("modified") => match parse_date(v) {
                    Some(d) => self.modified = Some(d),
                    None => self.warnings.push(format!("modified:{v}")),
                },
                Some("tag") if !v.is_empty() => self.tags.push(v.to_string()),
                Some("ignored") => self.include_ignored = matches!(v.to_ascii_lowercase().as_str(), "yes" | "true" | "1" | "on"),
                _ => {}
            }
        }
        self.tokens = tokens;
    }

    /// True if nothing would be matched on (empty box, or only `ignored:` set).
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty() && self.content.is_none() && self.kinds.is_empty() && self.exts.is_empty() && self.size.is_none() && self.modified.is_none() && self.tags.is_empty()
    }

    /// Canonical text form (round-trips through `parse`).
    pub fn to_text(&self) -> String {
        self.tokens
            .iter()
            .map(|t| {
                let escaped = t.value.replace('\\', "\\\\").replace('"', "\\\"");
                let v = if t.value.contains(char::is_whitespace) || escaped != t.value {
                    format!("\"{escaped}\"")
                } else {
                    escaped
                };
                match &t.key {
                    Some(k) => format!("{k}:{v}"),
                    None => v,
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Sets `key:value`, replacing an existing token with that key (or appending).
    pub fn set(&mut self, key: &str, value: &str) {
        let key = key.to_ascii_lowercase();
        match self.tokens.iter_mut().find(|t| t.key.as_deref() == Some(key.as_str())) {
            Some(t) => t.value = value.to_string(),
            None => self.tokens.push(Token { key: Some(key), value: value.to_string() }),
        }
        self.derive();
    }

    /// Removes every token with `key`.
    pub fn remove(&mut self, key: &str) {
        self.tokens.retain(|t| t.key.as_deref() != Some(key));
        self.derive();
    }

    /// Adds or removes one kind from the `kind:` list.
    pub fn toggle_kind(&mut self, k: Kind) {
        let mut kinds = self.kinds.clone();
        if let Some(i) = kinds.iter().position(|x| *x == k) {
            kinds.remove(i);
        } else {
            kinds.push(k);
        }
        if kinds.is_empty() {
            self.remove("kind");
        } else {
            let v = kinds.iter().map(|k| k.name()).collect::<Vec<_>>().join(",");
            self.tokens.retain(|t| t.key.as_deref() != Some("kind"));
            self.tokens.push(Token { key: Some("kind".into()), value: v });
            self.derive();
        }
    }

    /// The token value for `key`, if present (for menu checkmarks).
    pub fn get(&self, key: &str) -> Option<&str> {
        self.tokens.iter().find(|t| t.key.as_deref() == Some(key)).map(|t| t.value.as_str())
    }

    /// Free-text part only, as typed (used when switching on content search).
    pub fn free_text(&self) -> String {
        self.tokens.iter().filter(|t| t.key.is_none()).map(|t| t.value.as_str()).collect::<Vec<_>>().join(" ")
    }

    /// Moves the free text into `content:` (menu "Search file contents").
    pub fn enable_content(&mut self) {
        let text = self.free_text();
        if text.is_empty() {
            return;
        }
        self.tokens.retain(|t| t.key.is_some());
        self.tokens.push(Token { key: Some("content".into()), value: text });
        self.derive();
    }

    /// Moves `content:` back into free text.
    pub fn disable_content(&mut self) {
        if let Some(v) = self.get("content").map(str::to_owned) {
            self.tokens.retain(|t| t.key.as_deref() != Some("content"));
            self.tokens.insert(0, Token { key: None, value: v });
            self.derive();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_everything() {
        let q = Query::parse(r#"pir init content:"gpio_init(" kind:code,image ext:.C,h size:>10MB modified:>2026-01-01 ignored:yes bogus:x"#);
        assert_eq!(q.terms, vec!["pir", "init", "bogus:x"]);
        assert_eq!(q.content.as_deref(), Some("gpio_init("));
        assert_eq!(q.kinds, vec![Kind::Code, Kind::Image]);
        assert_eq!(q.exts, vec!["c", "h"]);
        assert_eq!(q.size, Some(SizeFilter::Gt(10 * 1024 * 1024)));
        assert_eq!(q.modified, Some(DateFilter::After(NaiveDate::from_ymd_opt(2026, 1, 1).unwrap())));
        assert!(q.include_ignored);
        assert!(q.warnings.is_empty());
        assert!(!q.is_empty());
    }

    #[test]
    fn warnings_and_empty() {
        let q = Query::parse("size:huge-ish modified:yesterday kind:spaceship");
        assert_eq!(q.warnings.len(), 3);
        assert!(q.is_empty());
        assert!(Query::parse("   ").is_empty());
        assert!(Query::parse("ignored:yes").is_empty());
        assert_eq!(Query::parse("size:empty").size, Some(SizeFilter::Empty));
        assert_eq!(Query::parse("size:<=1.5kb").size, Some(SizeFilter::Le(1536)));
    }

    #[test]
    fn round_trip_and_edits() {
        let mut q = Query::parse(r#"main  content:"hello world" kind:image"#);
        assert_eq!(q.to_text(), r#"main content:"hello world" kind:image"#);
        assert_eq!(Query::parse(&q.to_text()), q);
        q.set("size", ">1MB");
        assert_eq!(q.to_text(), r#"main content:"hello world" kind:image size:>1MB"#);
        q.set("size", "large");
        assert_eq!(q.size, Some(SizeFilter::Large));
        q.toggle_kind(Kind::Video);
        assert_eq!(q.kinds, vec![Kind::Image, Kind::Video]);
        q.toggle_kind(Kind::Image);
        q.toggle_kind(Kind::Video);
        assert!(q.kinds.is_empty() && q.get("kind").is_none());
        q.remove("content");
        assert_eq!(q.to_text(), "main size:large");
    }

    #[test]
    fn escaped_quotes_round_trip() {
        let q = Query::parse(r#"content:"say \"hi\"""#);
        assert_eq!(q.content.as_deref(), Some(r#"say "hi""#));
        assert_eq!(Query::parse(&q.to_text()), q);
    }

    #[test]
    fn tags_token() {
        let q = Query::parse(r#"tag:red tag:"Client X" report"#);
        assert_eq!(q.tags, vec!["red", "Client X"]);
        assert!(!Query::parse("tag:blue").is_empty());
    }

    #[test]
    fn content_toggle_moves_free_text() {
        let mut q = Query::parse("gpio init kind:code");
        q.enable_content();
        assert_eq!(q.content.as_deref(), Some("gpio init"));
        assert!(q.terms.is_empty());
        q.disable_content();
        assert_eq!(q.terms, vec!["gpio init"]);
        assert!(q.content.is_none());
    }
}
