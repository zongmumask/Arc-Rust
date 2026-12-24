#[cfg(target_os = "macos")]
mod macos {
    use objc2::ffi;
    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2::{msg_send, sel};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRunLoopGetMain() -> *mut std::ffi::c_void;
        fn CFRunLoopStop(rl: *mut std::ffi::c_void);
    }

    static REQUESTED: AtomicBool = AtomicBool::new(false);
    static WAITING: AtomicBool = AtomicBool::new(false);
    static CONTEXT: Mutex<Option<egui::Context>> = Mutex::new(None);
    static INSTALLED: AtomicBool = AtomicBool::new(false);

    unsafe fn shared_application() -> *mut AnyObject {
        let class = AnyClass::get("NSApplication").expect("NSApplication class");
        msg_send![class, sharedApplication]
    }

    unsafe extern "C" fn application_should_reopen(
        _this: *mut AnyObject,
        _selector: Sel,
        _has_visible_windows: bool,
    ) -> bool {
        REQUESTED.store(true, Ordering::SeqCst);
        if let Ok(guard) = CONTEXT.lock() {
            if let Some(ctx) = guard.as_ref() {
                ctx.request_repaint();
            }
        }
        if WAITING.load(Ordering::SeqCst) {
            let app = shared_application();
            let _: () = msg_send![app, stop: std::ptr::null_mut::<AnyObject>()];
            unsafe { CFRunLoopStop(CFRunLoopGetMain()) };
        }
        true
    }

    pub fn install_delegate() {
        if INSTALLED.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(class) = AnyClass::get("WinitApplicationDelegate") else {
            log::warn!("Dock reopen: WinitApplicationDelegate class not found");
            INSTALLED.store(false, Ordering::SeqCst);
            return;
        };
        let selector = sel!(applicationShouldHandleReopen:hasVisibleWindows:);
        let imp: Imp = unsafe { std::mem::transmute(application_should_reopen as *const ()) };
        let class_ptr = class as *const AnyClass;
        unsafe {
            let added = ffi::class_addMethod(
                class_ptr.cast_mut() as *mut ffi::objc_class,
                selector.as_ptr(),
                Some(imp),
                c"B@:B".as_ptr(),
            );
            if added == ffi::NO {
                let method = ffi::class_getInstanceMethod(
                    class_ptr.cast_mut() as *mut ffi::objc_class,
                    selector.as_ptr(),
                );
                if !method.is_null() {
                    ffi::method_setImplementation(method as *mut ffi::objc_method, Some(imp));
                }
            }
        }
    }

    pub fn install(ctx: &egui::Context) {
        install_delegate();
        if let Ok(mut guard) = CONTEXT.lock() {
            *guard = Some(ctx.clone());
        }
    }

    pub fn clear_request() {
        REQUESTED.store(false, Ordering::SeqCst);
    }

    fn take_request() -> bool {
        REQUESTED.swap(false, Ordering::SeqCst)
    }

    pub fn wait_for_reopen() {
        if take_request() {
            return;
        }
        WAITING.store(true, Ordering::SeqCst);
        if take_request() {
            WAITING.store(false, Ordering::SeqCst);
            return;
        }
        unsafe {
            let app = shared_application();
            let _: () = msg_send![app, run];
        }
        WAITING.store(false, Ordering::SeqCst);
        let _ = take_request();
    }
}

#[cfg(not(target_os = "macos"))]
pub fn install(_ctx: &egui::Context) {}

#[cfg(not(target_os = "macos"))]
pub fn install_delegate() {}

#[cfg(not(target_os = "macos"))]
pub fn clear_request() {}

#[cfg(not(target_os = "macos"))]
pub fn wait_for_reopen() {
    std::thread::park();
}

#[cfg(target_os = "macos")]
pub use macos::{clear_request, install, install_delegate, wait_for_reopen};
#[cfg(not(target_os = "macos"))]
pub use {clear_request, install, install_delegate, wait_for_reopen};
