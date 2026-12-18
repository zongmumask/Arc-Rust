//! Dock name and icon for development launches (a bare
//! `target/debug/arc-pdf-app` has no bundle to supply `CFBundleName` /
//! `CFBundleIconFile`). The packaged .app declares both in Info.plist.

use objc2::msg_send;
use objc2::runtime::{AnyClass, AnyObject};
use std::ffi::c_void;

const ICON: &[u8] = include_bytes!("../../../../assets/AppIcon.icns");

/// Set the application (Dock) icon from the bundled `.icns` data.
/// Call once on the main thread, before `app.run`.
pub fn set_dock_icon() {
    unsafe {
        let Some(app_class) = AnyClass::get("NSApplication") else {
            return;
        };
        let Some(data_class) = AnyClass::get("NSData") else {
            return;
        };
        let Some(image_class) = AnyClass::get("NSImage") else {
            return;
        };

        let app: *mut AnyObject = msg_send![app_class, sharedApplication];
        let data: *mut AnyObject = msg_send![
            data_class,
            dataWithBytes: ICON.as_ptr() as *const c_void length: ICON.len()
        ];
        let image: *mut AnyObject = msg_send![image_class, alloc];
        let image: *mut AnyObject = msg_send![image, initWithData: data];
        if image.is_null() {
            return;
        }
        let _: () = msg_send![app, setApplicationIconImage: image];
        let _: () = msg_send![image, release];
    }
}
