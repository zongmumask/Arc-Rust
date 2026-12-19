//! Native window close helpers. Using GPUI's `remove_window()` directly skips
//! AppKit's own close path and can trigger an `_NSTouchBarFinderObservation`
//! KVO exception. Going through `NSWindow.performClose:` keeps the native
//! teardown balanced and GPUI's `on_close` callback still removes the window.

use gpui::Window;

#[cfg(target_os = "macos")]
pub fn native_close(window: &mut Window) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return;
    };
    let view = appkit.ns_view.as_ptr() as *mut AnyObject;
    let ns_window: *mut AnyObject = unsafe { msg_send![view, window] };
    if !ns_window.is_null() {
        let _: () =
            unsafe { msg_send![ns_window, performClose: std::ptr::null_mut::<AnyObject>()] };
    }
}

#[cfg(not(target_os = "macos"))]
pub fn native_close(window: &mut Window) {
    window.remove_window();
}
