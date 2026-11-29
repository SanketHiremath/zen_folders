//! Window moving for a window whose titlebar area holds draggable tabs.
//!
//! The window is created unmovable (so macOS never turns a tab drag into a window move); the empty
//! part of the tab strip calls `begin_window_drag` to move it natively instead.

use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;

/// Starts a native window move from the current mouse-down (call while handling it).
pub fn begin_window_drag() -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let app = NSApplication::sharedApplication(mtm);
    let (Some(event), Some(window)) = (app.currentEvent(), app.keyWindow().or_else(|| app.mainWindow())) else {
        return false;
    };
    window.performWindowDragWithEvent(&event);
    true
}
