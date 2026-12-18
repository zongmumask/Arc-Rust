//! macOS native actions used by the PDF context menu.
//!
//! Mirrors the AppKit calls in ArcPDF-macOS `PDFView.swift`: Look Up uses
//! `NSView.showDefinitionForAttributedString:atPoint:`, Translate tries the
//! system service, and Finder / search go through `NSWorkspace`.

use std::path::Path;

use gpui::Window;
use objc2::msg_send;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
/// Look Up: AppKit's dictionary popover, anchored to a temporary NSView.
pub(crate) fn native_lookup(text: &str) {
    if AnyClass::get("NSApplication").is_none() {
        return;
    }
    unsafe {
        let app: *mut AnyObject = msg_send![objc2::class!(NSApplication), sharedApplication];
        let window: *mut AnyObject = msg_send![app, keyWindow];
        if window.is_null() {
            return;
        }
        let content: *mut AnyObject = msg_send![window, contentView];
        if content.is_null() {
            return;
        }
        let bounds: NSRect = msg_send![content, bounds];

        let anchor: *mut AnyObject = msg_send![objc2::class!(NSView), alloc];
        let frame = NSRect::new(
            NSPoint::new(bounds.size.width / 2., bounds.size.height / 2.),
            NSSize::new(1., 1.),
        );
        let anchor: *mut AnyObject = msg_send![anchor, initWithFrame:frame];
        let _: () = msg_send![content, addSubview:anchor];

        let string = NSString::from_str(text);
        let font: *mut AnyObject = msg_send![objc2::class!(NSFont), systemFontOfSize:14.0f64];
        let font_key = NSString::from_str("NSFont");
        let attrs: *mut AnyObject =
            msg_send![objc2::class!(NSDictionary), dictionaryWithObject:font forKey:&*font_key];
        let attr: *mut AnyObject = msg_send![objc2::class!(NSAttributedString), alloc];
        let attr: *mut AnyObject = msg_send![attr, initWithString:&*string attributes:attrs];
        if !attr.is_null() {
            let _: () = msg_send![anchor, showDefinitionForAttributedString:attr atPoint:NSPoint::new(0., 0.)];
        }
        let _: () =
            msg_send![anchor, performSelector:objc2::sel!(removeFromSuperview) afterDelay:3.0f64];
    }
}

/// Translate: try the system "Translate" service. If it is not registered
/// this is a no-op; SwiftUI's `.translationPresentation` has no ObjC selector.
pub(crate) fn native_translate(text: &str) {
    unsafe {
        let pasteboard: *mut AnyObject = msg_send![objc2::class!(NSPasteboard), generalPasteboard];
        let _: () = msg_send![pasteboard, clearContents];
        let string = NSString::from_str(text);
        let string_type = NSString::from_str("public.utf8-plain-text");
        let _: () = msg_send![pasteboard, setString:&*string forType:&*string_type];
        let name = NSString::from_str("Translate");
        let _: bool =
            msg_send![objc2::class!(NSApplication), performService:&*name onPasteboard:pasteboard];
    }
}

/// `NSPrintOperation` needs a printable view; the Rust renderer does not
/// expose one. Kept as a placeholder until a print pipeline exists.
pub(crate) fn native_print() {}

/// Reveal the document in Finder.
pub(crate) fn native_show_in_finder(path: &Path) {
    unsafe {
        let workspace: *mut AnyObject = msg_send![objc2::class!(NSWorkspace), sharedWorkspace];
        let url: *mut AnyObject = msg_send![objc2::class!(NSURL), fileURLWithPath:&*NSString::from_str(&path.to_string_lossy())];
        let array: *mut AnyObject = msg_send![objc2::class!(NSArray), arrayWithObject:url];
        let _: () = msg_send![workspace, activateFileViewerSelectingURLs:array];
    }
}

/// `NSSharingServicePicker` needs an AppKit anchor plus a Rust↔ObjC delegate.
/// Kept as a placeholder until that bridge exists.
pub(crate) fn native_share(_path: &Path, _window: &Window) {}

/// Set Arc PDF as the default app for PDF documents via LaunchServices.
/// Requires a `UTType` object (UniformTypeIdentifiers); left as a placeholder
/// until that framework is bridged.
pub(crate) fn native_set_default_pdf_app() {
    log::info!("Set as Default PDF App requested (not wired on this build)");
}

/// Open a URL with the system default browser.
pub(crate) fn native_open_url(url: &str) {
    unsafe {
        let workspace: *mut AnyObject = msg_send![objc2::class!(NSWorkspace), sharedWorkspace];
        let ns_url: *mut AnyObject =
            msg_send![objc2::class!(NSURL), URLWithString:&*NSString::from_str(url)];
        if !ns_url.is_null() {
            let _: bool = msg_send![workspace, openURL:ns_url];
        }
    }
}

/// Speak text using the macOS system `say` command. Mirrors the
/// AVSpeechSynthesizer path in Arc-macOS AIChatPanelController.swift:343-473.
pub(crate) fn native_speak(text: &str, rate: f32) {
    use std::process::Command;
    let _ = Command::new("say")
        .arg("-r")
        .arg(format!("{}", (140.0 * rate) as u32))
        .arg(text)
        .spawn();
}
