//! macOS Dock reopen support.
//!
//! eframe/winit 0.30 does not expose `applicationShouldHandleReopen:`.
//! We add that selector to winit's `WinitApplicationDelegate` so clicking the
//! Dock icon after hiding the window requests a repaint. The app then shows
//! the viewport again, preserving its current view and open documents.

#[cfg(target_os = "macos")]
mod macos {
    use objc2::ffi;
    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2::sel;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    static REQUESTED: AtomicBool = AtomicBool::new(false);
    static CONTEXT: Mutex<Option<egui::Context>> = Mutex::new(None);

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
        true
    }

    pub fn install(ctx: &egui::Context) {
        if let Ok(mut guard) = CONTEXT.lock() {
            *guard = Some(ctx.clone());
        }
        let Some(class) = AnyClass::get("WinitApplicationDelegate") else {
            log::warn!("Dock reopen: WinitApplicationDelegate class not found");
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
                    class_ptr as *const ffi::objc_class,
                    selector.as_ptr(),
                );
                if !method.is_null() {
                    ffi::method_setImplementation(method as *mut ffi::objc_method, Some(imp));
                }
            }
        }
    }

    pub fn take_request() -> bool {
        REQUESTED.swap(false, Ordering::SeqCst)
    }
}

#[cfg(not(target_os = "macos"))]
pub fn install(_ctx: &egui::Context) {}

#[cfg(not(target_os = "macos"))]
pub fn take_request() -> bool {
    false
}

#[cfg(target_os = "macos")]
pub use macos::{install, take_request};
