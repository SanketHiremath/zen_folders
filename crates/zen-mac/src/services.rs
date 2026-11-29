//! macOS Services provider: "Open in Zen Folders" (declared in Info.plist as `NSMessage = openInZen`).

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSPasteboard};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString};
use std::cell::RefCell;
use std::path::PathBuf;

type Callback = Box<dyn Fn(Vec<PathBuf>)>;

thread_local! {
    static CALLBACK: RefCell<Option<Callback>> = const { RefCell::new(None) };
    // NSApplication holds its services provider weakly; keep ours alive.
    static PROVIDER: RefCell<Option<Retained<ServicesProvider>>> = const { RefCell::new(None) };
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; this type does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ZenServicesProvider"]
    struct ServicesProvider;

    impl ServicesProvider {
        /// `- (void)openInZen:(NSPasteboard *)pb userData:(NSString *)data error:(NSString **)err`
        #[unsafe(method(openInZen:userData:error:))]
        fn open_in_zen(&self, pb: &NSPasteboard, _data: Option<&NSString>, _err: *mut *mut NSString) {
            let paths = crate::read_files_from(pb);
            if paths.is_empty() {
                return;
            }
            CALLBACK.with(|c| {
                if let Some(cb) = c.borrow().as_ref() {
                    cb(paths);
                }
            });
        }
    }

    unsafe impl NSObjectProtocol for ServicesProvider {}
);

/// Registers the provider; `callback` runs on the main thread with the requested paths.
pub fn register(callback: impl Fn(Vec<PathBuf>) + 'static) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    CALLBACK.with(|c| *c.borrow_mut() = Some(Box::new(callback)));
    let provider: Retained<ServicesProvider> = {
        let this = ServicesProvider::alloc(mtm).set_ivars(());
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    };
    // SAFETY: main thread; the provider is kept alive in PROVIDER for the app's lifetime.
    unsafe { NSApplication::sharedApplication(mtm).setServicesProvider(Some(&*provider as &AnyObject)) };
    objc2_app_kit::NSUpdateDynamicServices();
    PROVIDER.with(|p| *p.borrow_mut() = Some(provider));
}
