//! Files that the Finder and the Dock hand over, to a program that starts and to one that runs.
//!
//! The system asks the delegate of the application for this. That object belongs to winit, which has no way to add to it, so
//! the method is added while the application starts: later than winit makes the delegate, and before the first files come.

use std::ffi::CStr;
use std::path::PathBuf;
use std::sync::Mutex;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, NSObject, Sel};
use objc2::{ClassType, MainThreadMarker, define_class, ffi, msg_send, sel};
use objc2_app_kit::{NSApplication, NSApplicationWillFinishLaunchingNotification};
use objc2_foundation::{NSArray, NSDictionary, NSNotificationCenter, NSURL, NSUserDefaults, ns_string};

#[derive(Default)]
struct Opened {
    files: Vec<PathBuf>,
    ctx: Option<egui::Context>,
}

static OPENED: Mutex<Opened> = Mutex::new(Opened { files: Vec::new(), ctx: None });

fn opened() -> std::sync::MutexGuard<'static, Opened> {
    OPENED.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses, and there is nothing to drop.
    #[unsafe(super(NSObject))]
    #[name = "RslicerLaunch"]
    struct Launch;

    impl Launch {
        #[unsafe(method(willFinishLaunching:))]
        fn will_finish_launching(&self, _notification: &AnyObject) {
            let Some(main) = MainThreadMarker::new() else { return };
            let app = NSApplication::sharedApplication(main);
            let Some(delegate) = app.delegate() else {
                tracing::warn!("no application delegate: files from the Finder will not open");
                return;
            };
            let object: &AnyObject = delegate.as_ref();
            const TYPES: &CStr = c"v@:@@";
            // SAFETY: the function has the signature that the selector and the encoding say. Adding a method that a class
            // does not have changes nothing for others.
            let is_added = unsafe {
                let class: *const AnyClass = object.class();
                let imp = std::mem::transmute::<OpenUrls, Imp>(open_urls);
                ffi::class_addMethod(class.cast_mut(), sel!(application:openURLs:), imp, TYPES.as_ptr())
            };
            if !is_added.as_bool() {
                tracing::warn!("the application delegate opens files itself");
            }
            // Methods are looked up when the delegate is set.
            app.setDelegate(Some(&delegate));
        }
    }
);

type OpenUrls = unsafe extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, &NSArray<NSURL>);

unsafe extern "C-unwind" fn open_urls(_: &AnyObject, _: Sel, _app: &AnyObject, urls: &NSArray<NSURL>) {
    let mut opened = opened();
    opened.files.extend(urls.iter().filter_map(|url| url.path()).map(|path| PathBuf::from(path.to_string())));
    if let Some(ctx) = &opened.ctx {
        ctx.request_repaint();
    }
}

/// Must be called on the main thread, before the application runs.
pub fn accept_files() {
    // What stands on the command line is ours to read. The system would hand it over a second time.
    let no = ns_string!("NO");
    let defaults = NSDictionary::from_slices(&[ns_string!("NSTreatUnknownArgumentsAsOpen")], &[no.as_ref()]);
    // SAFETY: the value is a string, as the system expects it. `Launch` has the method, and lives on.
    unsafe {
        NSUserDefaults::standardUserDefaults().registerDefaults(&defaults);
        let launch: Retained<Launch> = msg_send![Launch::class(), new];
        NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
            &launch,
            sel!(willFinishLaunching:),
            Some(NSApplicationWillFinishLaunchingNotification),
            None,
        );
        std::mem::forget(launch);
    }
}

/// The files that came since the last time. `ctx` is woken for more.
pub fn take_files(ctx: &egui::Context) -> Vec<PathBuf> {
    let mut opened = opened();
    opened.ctx.get_or_insert_with(|| ctx.clone());
    std::mem::take(&mut opened.files)
}
