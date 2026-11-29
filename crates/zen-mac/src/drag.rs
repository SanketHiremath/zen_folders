//! Native outbound file drags (to Finder, Mail, editors, ...).

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, AllocAnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession,
    NSDraggingSource, NSPasteboardWriting, NSWorkspace,
};
use objc2_foundation::{NSArray, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURL};
use std::path::PathBuf;

define_class!(
    // SAFETY: NSObject has no subclassing requirements; this type does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ZenDragSource"]
    struct DragSource;

    unsafe impl NSObjectProtocol for DragSource {}

    unsafe impl NSDraggingSource for DragSource {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn source_mask(&self, _session: &NSDraggingSession, _context: NSDraggingContext) -> NSDragOperation {
            // The destination picks: Finder moves on the same volume, copies across volumes.
            NSDragOperation::Copy | NSDragOperation::Move | NSDragOperation::Generic | NSDragOperation::Link
        }
    }
);

impl DragSource {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

/// Starts a system drag of `paths` from the current mouse event. Must be called on the main
/// thread while handling a mouse-down/drag event. Returns false if no session could start.
pub fn begin_file_drag(paths: &[PathBuf]) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let app = NSApplication::sharedApplication(mtm);
    let (Some(event), Some(window)) = (app.currentEvent(), app.keyWindow().or_else(|| app.mainWindow())) else {
        return false;
    };
    let Some(view) = window.contentView() else { return false };
    let loc = view.convertPoint_fromView(event.locationInWindow(), None);
    let ws = NSWorkspace::sharedWorkspace();
    let items: Vec<Retained<NSDraggingItem>> = paths
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            let s = p.to_str()?;
            let ns = NSString::from_str(s);
            let url = NSURL::fileURLWithPath(&ns);
            let writer: Retained<ProtocolObject<dyn NSPasteboardWriting>> = ProtocolObject::from_retained(url);
            let item = NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), &writer);
            let icon = ws.iconForFile(&ns);
            let off = (i.min(4) * 6) as f64;
            let frame = NSRect::new(NSPoint::new(loc.x - 16.0 + off, loc.y - 16.0 - off), NSSize::new(32.0, 32.0));
            // SAFETY: `icon` is an NSImage, which is a valid dragging-frame contents object.
            unsafe { item.setDraggingFrame_contents(frame, Some(&*icon as &AnyObject)) };
            Some(item)
        })
        .collect();
    if items.is_empty() {
        return false;
    }
    let source = DragSource::new(mtm);
    let arr = NSArray::from_retained_slice(&items);
    // The session retains its source for the duration of the drag.
    view.beginDraggingSessionWithItems_event_source(&arr, &event, ProtocolObject::from_ref(&*source));
    true
}
