//! What the system asks the delegate of the application: to open files that the Finder and the Dock hand over, and whether it
//! may quit, which also comes from the Dock and from logging out.
//!
//! The delegate belongs to winit, which has no way to add to it, so the methods are added while the application starts: later
//! than winit makes the delegate, and before the first files come.

use std::ffi::CStr;
use std::path::PathBuf;
use std::sync::Mutex;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, NSObject, Sel};
use objc2::{ClassType, MainThreadMarker, define_class, ffi, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationTerminateReply, NSApplicationWillFinishLaunchingNotification,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSNotificationCenter, NSUInteger, NSURL, NSUserDefaults, ns_string,
};

struct Asked {
    files: Vec<PathBuf>,
    /// The system wants the application to quit.
    quit: bool,
    /// Something would be lost.
    must_ask: bool,
    ctx: Option<egui::Context>,
}

static ASKED: Mutex<Asked> = Mutex::new(Asked { files: Vec::new(), quit: false, must_ask: false, ctx: None });

fn asked() -> std::sync::MutexGuard<'static, Asked> {
    ASKED.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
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
                tracing::warn!("no application delegate: files from the Finder will not open, and quitting will not ask");
                return;
            };
            let object: &AnyObject = delegate.as_ref();
            const OPENS: &CStr = c"v@:@@";
            const QUITS: &CStr = c"Q@:@";
            let class: *const AnyClass = object.class();
            // SAFETY: the functions have the signatures that the selectors and the encodings say. Adding a method that a
            // class does not have changes nothing for others.
            let (opens, quits) = unsafe {
                let open = std::mem::transmute::<OpenUrls, Imp>(open_urls);
                let quit = std::mem::transmute::<ShouldTerminate, Imp>(should_terminate);
                let class = class.cast_mut();
                (
                    ffi::class_addMethod(class, sel!(application:openURLs:), open, OPENS.as_ptr()),
                    ffi::class_addMethod(class, sel!(applicationShouldTerminate:), quit, QUITS.as_ptr()),
                )
            };
            if !opens.as_bool() || !quits.as_bool() {
                tracing::warn!("the application delegate opens files or quits by itself");
            }
            // Methods are looked up when the delegate is set.
            app.setDelegate(Some(&delegate));
        }
    }
);

type OpenUrls = unsafe extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, &NSArray<NSURL>);

unsafe extern "C-unwind" fn open_urls(_: &AnyObject, _: Sel, _app: &AnyObject, urls: &NSArray<NSURL>) {
    let mut asked = asked();
    asked.files.extend(urls.iter().filter_map(|url| url.path()).map(|path| PathBuf::from(path.to_string())));
    if let Some(ctx) = &asked.ctx {
        ctx.request_repaint();
    }
}

type ShouldTerminate = unsafe extern "C-unwind" fn(&AnyObject, Sel, &AnyObject) -> NSUInteger;

unsafe extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _app: &AnyObject) -> NSUInteger {
    let mut asked = asked();
    if !asked.must_ask {
        return NSApplicationTerminateReply::TerminateNow.0;
    }
    // It quits by itself once the user has agreed.
    asked.quit = true;
    if let Some(ctx) = &asked.ctx {
        ctx.request_repaint();
    }
    drop(asked);
    // The question must be seen.
    show_window();
    NSApplicationTerminateReply::TerminateCancel.0
}

/// Brings the window back from the Dock, where nothing is drawn and so nothing would happen.
pub fn show_window() {
    let Some(main) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(main);
    for window in app.windows().iter().filter(|window| window.isMiniaturized()) {
        window.deminiaturize(None);
    }
    app.activate();
}

/// Whether the system wants the application to quit, since the last call. `must_ask` says whether anything would be lost.
pub fn wants_quit(must_ask: bool) -> bool {
    let mut asked = asked();
    asked.must_ask = must_ask;
    std::mem::take(&mut asked.quit)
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
    let mut asked = asked();
    asked.ctx.get_or_insert_with(|| ctx.clone());
    std::mem::take(&mut asked.files)
}
