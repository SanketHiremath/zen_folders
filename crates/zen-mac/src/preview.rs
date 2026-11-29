//! Quick Look thumbnails, Spotlight metadata and the spacebar Quick Look panel.

use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImageRep};
use objc2_foundation::{NSArray, NSDate, NSDictionary, NSInteger, NSNumber, NSObject, NSObjectProtocol, NSString, NSURL};
use objc2_quick_look_thumbnailing::{
    QLThumbnailGenerationRequest, QLThumbnailGenerationRequestRepresentationTypes, QLThumbnailGenerator,
    QLThumbnailRepresentation,
};
use objc2_quick_look_ui::{QLPreviewItem, QLPreviewPanel, QLPreviewPanelDataSource};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use zen_preview::MetaValue;

/// A Quick Look thumbnail of `path`, at most `px` points on its longest side, rendered at
/// `scale` (2.0 on Retina), as PNG bytes. Blocks the calling thread (call from a background
/// thread) until generation finishes or `timeout` passes.
pub fn thumbnail(path: &Path, px: f64, scale: f64, timeout: Duration) -> Option<Vec<u8>> {
    let s = path.to_str()?;
    let (tx, rx) = std::sync::mpsc::sync_channel::<Option<Vec<u8>>>(1);
    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(s));
        // SAFETY: valid URL/size/scale; representation types is a plain bitmask.
        let request = unsafe {
            QLThumbnailGenerationRequest::initWithFileAtURL_size_scale_representationTypes(
                QLThumbnailGenerationRequest::alloc(),
                &url,
                objc2_foundation::NSSize::new(px, px),
                scale,
                QLThumbnailGenerationRequestRepresentationTypes::Thumbnail,
            )
        };
        let block = block2::RcBlock::new(move |rep: *mut QLThumbnailRepresentation, _err: *mut objc2_foundation::NSError| {
            let png = autoreleasepool(|_| {
                // SAFETY: Quick Look passes either null or a valid representation for the
                // duration of the callback.
                let rep = unsafe { rep.as_ref() }?;
                // SAFETY: a successful representation always carries a CGImage.
                let cg = unsafe { rep.CGImage() };
                let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &cg);
                // SAFETY: PNG with an empty, correctly typed properties dictionary.
                let data = unsafe { bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }?;
                Some(data.to_vec())
            });
            let _ = tx.try_send(png);
        });
        // SAFETY: the generator copies the request and retains the block until it is called.
        unsafe { QLThumbnailGenerator::sharedGenerator().generateBestRepresentationForRequest_completionHandler(&request, &block) };
    });
    rx.recv_timeout(timeout).ok().flatten()
}

fn convert(obj: &AnyObject) -> Option<MetaValue> {
    if let Some(s) = obj.downcast_ref::<NSString>() {
        return Some(MetaValue::Str(s.to_string()));
    }
    if let Some(n) = obj.downcast_ref::<NSNumber>() {
        return Some(MetaValue::Num(n.doubleValue()));
    }
    if let Some(d) = obj.downcast_ref::<NSDate>() {
        let secs = d.timeIntervalSince1970();
        return (secs >= 0.0).then(|| MetaValue::Date(UNIX_EPOCH + Duration::from_secs_f64(secs)));
    }
    if let Some(a) = obj.downcast_ref::<NSArray>() {
        let items: Vec<String> = a
            .iter()
            .filter_map(|o| o.downcast_ref::<NSString>().map(|s| s.to_string()))
            .collect();
        return Some(MetaValue::List(items));
    }
    None
}

/// Spotlight attributes of `path` (empty for unindexed files). Safe to call off the main thread.
pub fn metadata(path: &Path) -> Vec<(String, MetaValue)> {
    let Some(s) = path.to_str() else { return vec![] };
    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(s));
        let Some(item) = objc2_foundation::NSMetadataItem::initWithURL(objc2_foundation::NSMetadataItem::alloc(), &url) else {
            return vec![];
        };
        item.attributes()
            .iter()
            .filter_map(|key| {
                let v = item.valueForAttribute(&key)?;
                Some((key.to_string(), convert(&v)?))
            })
            .collect()
    })
}

/// Pixel dimensions of an image file, read from its header (fallback for unindexed volumes).
pub fn image_dimensions(path: &Path) -> Option<(u32, u32)> {
    let s = path.to_str()?;
    autoreleasepool(|_| {
        let rep = NSImageRep::imageRepWithContentsOfFile(&NSString::from_str(s))?;
        let (w, h) = (rep.pixelsWide(), rep.pixelsHigh());
        (w > 0 && h > 0).then_some((w as u32, h as u32))
    })
}

/// Last modification time helper used by callers to key caches.
pub fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

// ------------------------------------------------------------------ Quick Look panel

define_class!(
    // SAFETY: NSObject has no subclassing requirements; this type does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ZenQuickLookSource"]
    #[ivars = RefCell<Vec<Retained<NSURL>>>]
    struct QuickLookSource;

    unsafe impl NSObjectProtocol for QuickLookSource {}

    unsafe impl QLPreviewPanelDataSource for QuickLookSource {
        #[unsafe(method(numberOfPreviewItemsInPreviewPanel:))]
        fn count(&self, _panel: Option<&QLPreviewPanel>) -> NSInteger {
            self.ivars().borrow().len() as NSInteger
        }

        #[unsafe(method_id(previewPanel:previewItemAtIndex:))]
        fn item(&self, _panel: Option<&QLPreviewPanel>, index: NSInteger) -> Option<Retained<ProtocolObject<dyn QLPreviewItem>>> {
            let urls = self.ivars().borrow();
            let url = usize::try_from(index).ok().and_then(|i| urls.get(i)).cloned();
            url.map(ProtocolObject::from_retained)
        }
    }
);

impl QuickLookSource {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(RefCell::new(Vec::new()));
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

thread_local! {
    // The panel holds its data source weakly; keep ours alive for the app's lifetime.
    static SOURCE: RefCell<Option<Retained<QuickLookSource>>> = const { RefCell::new(None) };
}

/// Toggles the system Quick Look panel for `paths`, starting at `index`. Runs on the main
/// dispatch queue after the current UI event (outside GPUI's update cycle).
pub fn quick_look(paths: Vec<PathBuf>, index: usize) {
    dispatch2::DispatchQueue::main().exec_async(move || {
        let Some(mtm) = MainThreadMarker::new() else { return };
        // SAFETY: called on the main thread (marker above).
        let Some(panel) = (unsafe { QLPreviewPanel::sharedPreviewPanel(mtm) }) else { return };
        if panel.isVisible() {
            panel.orderOut(None);
            return;
        }
        if paths.is_empty() {
            return;
        }
        let urls: Vec<Retained<NSURL>> = paths
            .iter()
            .filter_map(|p| p.to_str().map(|s| NSURL::fileURLWithPath(&NSString::from_str(s))))
            .collect();
        let source = SOURCE.with(|cell| {
            let mut slot = cell.borrow_mut();
            slot.get_or_insert_with(|| QuickLookSource::new(mtm)).clone()
        });
        *source.ivars().borrow_mut() = urls;
        // SAFETY: `source` is kept alive in SOURCE; index is clamped to the item count.
        unsafe {
            panel.setDataSource(Some(ProtocolObject::from_ref(&*source)));
            panel.reloadData();
            panel.setCurrentPreviewItemIndex(index.min(paths.len() - 1) as NSInteger);
        }
        panel.makeKeyAndOrderFront(None);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn make_jpeg(dir: &Path) -> PathBuf {
        // Render a system icon to JPEG with `sips` (always present on macOS).
        let src = Path::new("/System/Library/CoreServices/CoreTypes.bundle/Contents/Resources/GenericDocumentIcon.icns");
        let out = dir.join("photo.jpg");
        let ok = Command::new("sips")
            .args(["-s", "format", "jpeg", "-z", "300", "200"])
            .arg(src)
            .arg("--out")
            .arg(&out)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        assert!(ok, "sips failed");
        out
    }

    #[test]
    fn thumbnail_of_image_and_text() {
        let t = tempfile::tempdir().unwrap();
        let jpg = make_jpeg(t.path());
        let png = thumbnail(&jpg, 256.0, 2.0, Duration::from_secs(10)).expect("jpeg thumbnail");
        assert_eq!(&png[1..4], b"PNG");
        let txt = t.path().join("a.txt");
        std::fs::write(&txt, "hello thumbnail").unwrap();
        // Text thumbnails exist on every macOS; just must not hang or panic.
        let _ = thumbnail(&txt, 128.0, 2.0, Duration::from_secs(10));
    }

    #[test]
    fn dimensions_and_metadata_dont_panic() {
        let t = tempfile::tempdir().unwrap();
        let jpg = make_jpeg(t.path());
        let (w, h) = image_dimensions(&jpg).unwrap();
        assert!(w > 0 && h > 0);
        // Fresh temp files usually aren't indexed yet; the call must still be safe.
        let _ = metadata(&jpg);
        assert!(image_dimensions(&t.path().join("missing.png")).is_none());
    }
}
