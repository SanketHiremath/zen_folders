//! Finder tags: reading the `com.apple.metadata:_kMDItemUserTags` extended attribute (a binary
//! plist array of `"Name\nColorIndex"` strings) and Finder's favourite-tag list.
//! Writing goes through `NSURLTagNamesKey` in `zen-mac` so Finder stays in sync.

use std::path::Path;
use std::process::Command;

pub const XATTR: &str = "com.apple.metadata:_kMDItemUserTags";

/// Finder's colour indices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TagColor {
    None,
    Gray,
    Green,
    Purple,
    Blue,
    Yellow,
    Red,
    Orange,
}

impl TagColor {
    pub fn from_index(i: u8) -> Self {
        match i {
            1 => Self::Gray,
            2 => Self::Green,
            3 => Self::Purple,
            4 => Self::Blue,
            5 => Self::Yellow,
            6 => Self::Red,
            7 => Self::Orange,
            _ => Self::None,
        }
    }

    /// Display colour (0xRRGGBB), matching Finder's palette.
    pub fn rgb(self) -> Option<u32> {
        Some(match self {
            Self::None => return None,
            Self::Gray => 0x9b9ba1,
            Self::Green => 0x30c252,
            Self::Purple => 0xb35ad8,
            Self::Blue => 0x2f84f6,
            Self::Yellow => 0xf6c42f,
            Self::Red => 0xf74c48,
            Self::Orange => 0xf79a2e,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Tag {
    pub name: String,
    pub color: TagColor,
}

impl Tag {
    fn parse(s: &str) -> Tag {
        match s.rsplit_once('\n') {
            Some((name, idx)) => Tag { name: name.to_string(), color: TagColor::from_index(idx.trim().parse().unwrap_or(0)) },
            None => Tag { name: s.to_string(), color: standard_color(s) },
        }
    }
}

/// Finder's seven colour tags, in menu order.
pub fn standard() -> [Tag; 7] {
    [
        ("Red", TagColor::Red),
        ("Orange", TagColor::Orange),
        ("Yellow", TagColor::Yellow),
        ("Green", TagColor::Green),
        ("Blue", TagColor::Blue),
        ("Purple", TagColor::Purple),
        ("Gray", TagColor::Gray),
    ]
    .map(|(n, c)| Tag { name: n.into(), color: c })
}

/// Colour of a tag by name when the stored value has no index (standard names only).
pub fn standard_color(name: &str) -> TagColor {
    standard().into_iter().find(|t| t.name.eq_ignore_ascii_case(name)).map(|t| t.color).unwrap_or(TagColor::None)
}

// `labels` below is macOS's list of label names in the system language, indexed by Finder's colour
// number (0 = none). It is empty if unavailable, which leaves the English names.

/// The seven colour tags, in menu order, named as this Mac names them.
pub fn standard_tags(labels: &[String]) -> [Tag; 7] {
    standard().map(|t| {
        let localized = labels.iter().enumerate().find(|(i, _)| TagColor::from_index(*i as u8) == t.color);
        match localized {
            Some((_, name)) => Tag { name: name.clone(), color: t.color },
            None => t,
        }
    })
}

/// Colour of a tag known only by name, such as a sidebar favourite (localized or English).
pub fn color_of(name: &str, labels: &[String]) -> TagColor {
    standard_tags(labels).into_iter().find(|t| t.name == name).map(|t| t.color).unwrap_or_else(|| standard_color(name))
}

/// Parses the raw attribute bytes.
pub fn parse(bytes: &[u8]) -> Vec<Tag> {
    match plist::Value::from_reader(std::io::Cursor::new(bytes)) {
        Ok(plist::Value::Array(items)) => items.iter().filter_map(|v| v.as_string()).map(Tag::parse).collect(),
        _ => Vec::new(),
    }
}

/// Tags on `path` (empty if none, or the filesystem has no extended attributes).
pub fn read(path: &Path) -> Vec<Tag> {
    match xattr::get(path, XATTR) {
        Ok(Some(bytes)) => parse(&bytes),
        _ => Vec::new(),
    }
}

/// Finder's sidebar tags (System Settings › Finder › Tags), falling back to the 7 colours.
pub fn favorites(labels: &[String]) -> Vec<String> {
    let out = Command::new("/usr/bin/defaults").args(["export", "com.apple.finder", "-"]).output();
    let names: Vec<String> = out
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| plist::Value::from_reader(std::io::Cursor::new(o.stdout)).ok())
        .and_then(|v| v.as_dictionary().and_then(|d| d.get("FavoriteTagNames")).and_then(|a| a.as_array()).cloned())
        .map(|a| a.iter().filter_map(|v| v.as_string()).filter(|s| !s.is_empty()).map(str::to_owned).collect())
        .unwrap_or_default();
    if names.is_empty() {
        standard_tags(labels).into_iter().map(|t| t.name).collect()
    } else {
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bytes macOS wrote for tags Red, "Client X", Blue (captured with `xattr -px`).
    const FINDER_BYTES: &[u8] = &[
        0x62, 0x70, 0x6C, 0x69, 0x73, 0x74, 0x30, 0x30, 0xA3, 0x01, 0x02, 0x03, 0x55, 0x52, 0x65, 0x64, 0x0A, 0x36, 0x5A, 0x43,
        0x6C, 0x69, 0x65, 0x6E, 0x74, 0x20, 0x58, 0x0A, 0x30, 0x56, 0x42, 0x6C, 0x75, 0x65, 0x0A, 0x34, 0x08, 0x0C, 0x12, 0x1D,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x24,
    ];

    #[test]
    fn parses_finder_bytes() {
        let tags = parse(FINDER_BYTES);
        assert_eq!(
            tags,
            vec![
                Tag { name: "Red".into(), color: TagColor::Red },
                Tag { name: "Client X".into(), color: TagColor::None },
                Tag { name: "Blue".into(), color: TagColor::Blue },
            ]
        );
        assert!(parse(b"garbage").is_empty());
    }

    #[test]
    fn reads_xattr_written_by_system_tool() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("a.txt");
        std::fs::write(&f, b"x").unwrap();
        assert!(read(&f).is_empty());
        let hex: String = FINDER_BYTES.iter().map(|b| format!("{b:02x}")).collect();
        let ok = Command::new("/usr/bin/xattr").args(["-wx", XATTR, &hex]).arg(&f).status().unwrap().success();
        assert!(ok);
        assert_eq!(read(&f).len(), 3);
    }

    fn chinese() -> Vec<String> {
        ["无", "灰色", "绿色", "紫色", "蓝色", "黄色", "红色", "橙色"].map(String::from).to_vec()
    }

    #[test]
    fn localized_names_have_colours() {
        assert_eq!(color_of("蓝色", &chinese()), TagColor::Blue);
        assert_eq!(color_of("橙色", &chinese()), TagColor::Orange);
        // English names still work, and unknown or "no colour" names stay uncoloured.
        assert_eq!(color_of("Blue", &chinese()), TagColor::Blue);
        assert_eq!(color_of("无", &chinese()), TagColor::None);
        assert_eq!(color_of("Client X", &chinese()), TagColor::None);
        assert_eq!(color_of("Red", &[]), TagColor::Red);
    }

    #[test]
    fn standard_tags_use_the_system_names() {
        let tags = standard_tags(&chinese());
        assert_eq!(tags[0], Tag { name: "红色".into(), color: TagColor::Red });
        assert_eq!(tags[4], Tag { name: "蓝色".into(), color: TagColor::Blue });
        assert_eq!(standard_tags(&[]), standard());
    }

    #[test]
    fn colours_and_favorites() {
        assert_eq!(standard_color("purple"), TagColor::Purple);
        assert_eq!(Tag::parse("Green").color, TagColor::Green);
        assert!(TagColor::None.rgb().is_none());
        assert!(!favorites(&[]).is_empty());
    }
}
