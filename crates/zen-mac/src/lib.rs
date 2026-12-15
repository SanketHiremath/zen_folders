//! macOS platform glue. Every `unsafe` block in Zen outside `zen-devices` lives here, behind a
//! safe API.

use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::ProtocolObject;
use objc2::AllocAnyThread;
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSImage, NSPasteboard, NSPasteboardTypeFileURL,
    NSPasteboardWriting, NSWorkspace,
};
use objc2_foundation::{NSArray, NSDictionary, NSFileManager, NSPoint, NSRect, NSSize, NSString, NSURL};
use objc2_uniform_type_identifiers::UTType;
use std::path::{Path, PathBuf};
use std::process::Command;

pub mod drag;
pub mod menu;
pub mod preview;
pub mod services;
pub mod share;
pub mod tags;
pub mod titlebar;

#[derive(Debug, thiserror::Error)]
pub enum MacError {
    #[error("{0}")]
    Cocoa(String),
    #[error("path is not valid UTF-8: {0}")]
    BadPath(PathBuf),
    #[error("failed to launch helper: {0}")]
    Launch(#[from] std::io::Error),
}

/// Forces the app's native UI light (`Some(false)`) or dark (`Some(true)`), or follows the
/// system (`None`). Does nothing off the main thread.
pub fn set_appearance(dark: Option<bool>) {
    let Some(mtm) = objc2::MainThreadMarker::new() else { return };
    autoreleasepool(|_| {
        // SAFETY: the appearance names are immutable AppKit constants.
        let appearance = dark.and_then(|d| unsafe {
            objc2_app_kit::NSAppearance::appearanceNamed(if d { objc2_app_kit::NSAppearanceNameDarkAqua } else { objc2_app_kit::NSAppearanceNameAqua })
        });
        objc2_app_kit::NSApplication::sharedApplication(mtm).setAppearance(appearance.as_deref());
    });
}

/// The user's first choice in System Settings › Language & Region, e.g. `zh-Hans-CN`.
pub fn preferred_language() -> String {
    autoreleasepool(|_| {
        objc2_foundation::NSLocale::preferredLanguages().firstObject().map(|s| s.to_string()).unwrap_or_default()
    })
}

fn file_url(p: &Path) -> Result<Retained<NSURL>, MacError> {
    let s = p.to_str().ok_or_else(|| MacError::BadPath(p.into()))?;
    Ok(NSURL::fileURLWithPath(&NSString::from_str(s)))
}

fn url_path(u: &NSURL) -> Option<PathBuf> {
    u.path().map(|s| PathBuf::from(s.to_string()))
}

/// Moves `path` to the Trash using NSFileManager (so Finder's "Put Back" works).
/// Returns the item's new location inside the Trash.
pub fn trash(path: &Path) -> Result<PathBuf, MacError> {
    autoreleasepool(|_| {
        let url = file_url(path)?;
        let fm = NSFileManager::defaultManager();
        let mut out: Option<Retained<NSURL>> = None;
        fm.trashItemAtURL_resultingItemURL_error(&url, Some(&mut out))
            .map_err(|e| MacError::Cocoa(e.localizedDescription().to_string()))?;
        Ok(out.as_deref().and_then(url_path).unwrap_or_default())
    })
}

/// Opens with the default application (like double-click in Finder).
pub fn open(path: &Path) -> Result<(), MacError> {
    run_open(&[path.as_os_str()])
}

/// Opens with a specific application bundle.
pub fn open_with(path: &Path, app: &Path) -> Result<(), MacError> {
    run_open(&["-a".as_ref(), app.as_os_str(), path.as_os_str()])
}

/// Reveals and selects the item in Finder.
pub fn reveal_in_finder(path: &Path) -> Result<(), MacError> {
    run_open(&["-R".as_ref(), path.as_os_str()])
}

/// Opens Terminal.app at `dir`.
pub fn open_in_terminal(dir: &Path) -> Result<(), MacError> {
    run_open(&["-a".as_ref(), "Terminal".as_ref(), dir.as_os_str()])
}

fn run_open(args: &[&std::ffi::OsStr]) -> Result<(), MacError> {
    let status = Command::new("/usr/bin/open").args(args).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(MacError::Cocoa(format!("open exited with {status}")))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppInfo {
    pub name: String,
    pub path: PathBuf,
}

/// Applications able to open `path`, default app first.
pub fn apps_for(path: &Path) -> Vec<AppInfo> {
    autoreleasepool(|_| {
        let Ok(url) = file_url(path) else { return vec![] };
        let ws = NSWorkspace::sharedWorkspace();
        let default = ws.URLForApplicationToOpenURL(&url).as_deref().and_then(url_path);
        let mut out: Vec<AppInfo> = Vec::new();
        let mut push = |p: PathBuf| {
            if out.iter().all(|a| a.path != p) {
                let name = p
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                out.push(AppInfo { name, path: p });
            }
        };
        if let Some(d) = default {
            push(d);
        }
        for u in ws.URLsForApplicationsToOpenURL(&url).iter() {
            if let Some(p) = url_path(&u) {
                push(p);
            }
        }
        out
    })
}

/// Writes file URLs to the general pasteboard (interoperates with Finder copy/paste).
/// Returns the pasteboard change count after writing.
pub fn pasteboard_write_files(paths: &[PathBuf]) -> Result<isize, MacError> {
    autoreleasepool(|_| {
        let objs: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = paths
            .iter()
            .map(|p| file_url(p).map(ProtocolObject::from_retained))
            .collect::<Result<_, _>>()?;
        let arr = NSArray::from_retained_slice(&objs);
        let pb = NSPasteboard::generalPasteboard();
        pb.clearContents();
        if pb.writeObjects(&arr) {
            Ok(pb.changeCount())
        } else {
            Err(MacError::Cocoa("pasteboard write failed".into()))
        }
    })
}

/// Reads file paths currently on the general pasteboard.
pub fn pasteboard_read_files() -> Vec<PathBuf> {
    autoreleasepool(|_| read_files_from(&NSPasteboard::generalPasteboard()))
}

/// File paths on any pasteboard (general, or one handed to a Services provider).
pub(crate) fn read_files_from(pb: &NSPasteboard) -> Vec<PathBuf> {
    {
        let Some(items) = pb.pasteboardItems() else { return vec![] };
        // SAFETY: NSPasteboardTypeFileURL is an immutable framework-provided constant.
        let ty = unsafe { NSPasteboardTypeFileURL };
        items
            .iter()
            .filter_map(|item| item.stringForType(ty))
            .filter_map(|s| NSURL::URLWithString(&s))
            .filter_map(|u| url_path(&u))
            .collect()
    }
}

pub fn pasteboard_change_count() -> isize {
    NSPasteboard::generalPasteboard().changeCount()
}

/// Icon for an item at `path` (honours custom icons, app icons, volume icons) as PNG bytes.
pub fn icon_png_for_path(path: &Path, px: f64) -> Option<Vec<u8>> {
    autoreleasepool(|_| {
        let s = path.to_str()?;
        let img = NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(s));
        image_png(&img, px)
    })
}

/// Generic icon for a file extension ("" = generic document, "/folder" = folder) as PNG bytes.
pub fn icon_png_for_ext(ext: &str, px: f64) -> Option<Vec<u8>> {
    autoreleasepool(|_| {
        let ws = NSWorkspace::sharedWorkspace();
        let ut = if ext == "/folder" {
            UTType::typeWithIdentifier(&NSString::from_str("public.folder"))
        } else if ext.is_empty() {
            UTType::typeWithIdentifier(&NSString::from_str("public.data"))
        } else {
            UTType::typeWithFilenameExtension(&NSString::from_str(ext))
        }?;
        let img = ws.iconForContentType(&ut);
        image_png(&img, px)
    })
}

pub(crate) fn image_png(img: &NSImage, px: f64) -> Option<Vec<u8>> {
    let mut rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(px, px));
    // SAFETY: `rect` is a valid, exclusively borrowed NSRect for the duration of the call; no
    // context or hints are passed.
    let cg = unsafe { img.CGImageForProposedRect_context_hints(&mut rect, None, None) }?;
    let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &cg);
    let props = NSDictionary::new();
    // SAFETY: PNG storage type with an empty, correctly typed properties dictionary.
    let data = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) }?;
    Some(data.to_vec())
}

/// Sets the Dock icon at runtime (so `cargo run` builds show the app icon too).
pub fn set_app_icon(png: &[u8]) {
    let Some(mtm) = objc2::MainThreadMarker::new() else { return };
    autoreleasepool(|_| {
        let data = objc2_foundation::NSData::with_bytes(png);
        if let Some(img) = NSImage::initWithData(NSImage::alloc(), &data) {
            // SAFETY: called on the main thread with a valid image.
            unsafe { objc2_app_kit::NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&img)) };
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trash_returns_location_and_removes_original() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("zen-trash-test.txt");
        std::fs::write(&f, b"x").unwrap();
        let loc = trash(&f).unwrap();
        assert!(!f.exists());
        assert!(loc.exists(), "trashed item at {loc:?}");
        std::fs::remove_file(loc).unwrap();
    }

    #[test]
    fn icons_render_png() {
        let png = icon_png_for_ext("txt", 32.0).unwrap();
        assert_eq!(&png[1..4], b"PNG");
        let png = icon_png_for_ext("/folder", 32.0).unwrap();
        assert_eq!(&png[1..4], b"PNG");
        assert!(icon_png_for_path(Path::new("/Applications"), 32.0).is_some());
    }

    #[test]
    fn apps_for_text_file() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("a.txt");
        std::fs::write(&f, b"x").unwrap();
        let apps = apps_for(&f);
        assert!(!apps.is_empty());
    }
}

