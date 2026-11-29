//! Native share sheet (AirDrop, Mail, Messages, …) via NSSharingServicePicker.

use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2::{AllocAnyThread, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSSharingServicePicker};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSRectEdge, NSSize, NSString, NSURL};
use std::path::PathBuf;

/// Shows the share picker for `paths`, anchored at `(x, y)` in the key window (top-left origin).
/// Runs on the main dispatch queue, after the current UI event has been handled.
pub fn show(paths: Vec<PathBuf>, x: f64, y: f64) {
    dispatch2::DispatchQueue::main().exec_async(move || {
        let Some(mtm) = MainThreadMarker::new() else { return };
        autoreleasepool(|_| {
            let app = NSApplication::sharedApplication(mtm);
            let Some(window) = app.keyWindow().or_else(|| app.mainWindow()) else { return };
            let Some(view) = window.contentView() else { return };
            let urls: Vec<Retained<AnyObject>> = paths
                .iter()
                .filter_map(|p| p.to_str())
                .map(|s| Retained::into_super(Retained::into_super(NSURL::fileURLWithPath(&NSString::from_str(s)))))
                .collect();
            if urls.is_empty() {
                return;
            }
            let items = NSArray::from_retained_slice(&urls);
            // SAFETY: items are NSURLs, a supported sharing item type.
            let picker = unsafe { NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), &items) };
            let h = view.bounds().size.height;
            let yy = if view.isFlipped() { y } else { h - y };
            let rect = NSRect::new(NSPoint::new(x - 1.0, yy - 1.0), NSSize::new(2.0, 2.0));
            picker.showRelativeToRect_ofView_preferredEdge(rect, &view, NSRectEdge::MinY);
        });
    });
}
