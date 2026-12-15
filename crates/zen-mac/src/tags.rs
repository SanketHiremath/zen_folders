//! Writing Finder tags through `NSURLTagNamesKey` (keeps Finder's colours and legacy labels in sync).

use crate::MacError;
use objc2::rc::autoreleasepool;
use objc2::runtime::AnyObject;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSArray, NSString, NSURLTagNamesKey, NSURL};
use std::path::Path;

/// Finder's colour-label names in the system language, indexed by colour number (0 = none).
/// Localized only when the app bundle sets `CFBundleAllowMixedLocalizations`.
pub fn localized_labels() -> Vec<String> {
    autoreleasepool(|_| NSWorkspace::sharedWorkspace().fileLabels().iter().map(|s| s.to_string()).collect())
}

/// Replaces the tags on `path` with `names` (empty clears them).
pub fn set_tags(path: &Path, names: &[String]) -> Result<(), MacError> {
    let s = path.to_str().ok_or_else(|| MacError::BadPath(path.into()))?;
    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(s));
        let items: Vec<_> = names.iter().map(|n| NSString::from_str(n)).collect();
        let arr = NSArray::from_retained_slice(&items);
        // SAFETY: an NSArray<NSString> is the documented value type for NSURLTagNamesKey, and the
        // key is an immutable Foundation constant.
        unsafe { url.setResourceValue_forKey_error(Some(&*arr as &AnyObject), NSURLTagNamesKey) }
            .map_err(|e| MacError::Cocoa(e.localizedDescription().to_string()))
    })
}

/// Adds or removes one tag, keeping the others.
pub fn toggle_tag(path: &Path, name: &str, on: bool) -> Result<(), MacError> {
    let mut names: Vec<String> = zen_core::tags::read(path).into_iter().map(|t| t.name).collect();
    let has = names.iter().any(|n| n.eq_ignore_ascii_case(name));
    match (on, has) {
        (true, false) => names.push(name.to_string()),
        (false, true) => names.retain(|n| !n.eq_ignore_ascii_case(name)),
        _ => return Ok(()),
    }
    set_tags(path, &names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zen_core::tags::{read, TagColor};

    #[test]
    fn round_trip_with_finder_colours() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("a.txt");
        std::fs::write(&f, b"x").unwrap();
        set_tags(&f, &["Red".into(), "Client X".into()]).unwrap();
        let tags = read(&f);
        assert_eq!(tags.len(), 2);
        assert_eq!(tags[0].color, TagColor::Red, "macOS stores the standard colour index");
        toggle_tag(&f, "Blue", true).unwrap();
        toggle_tag(&f, "red", false).unwrap();
        let names: Vec<_> = read(&f).into_iter().map(|t| t.name).collect();
        assert_eq!(names, vec!["Client X", "Blue"]);
        set_tags(&f, &[]).unwrap();
        assert!(read(&f).is_empty());
    }
}
