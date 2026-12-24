#[cfg(target_os = "macos")]
mod macos {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    const UNDERLAP: f64 = 12.0;

    #[derive(Clone, Copy, PartialEq)]
    enum GlassEdge {
        Left,
        Right,
    }

    #[derive(Clone, Copy, PartialEq)]
    struct Frame {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    }

    struct GlassView {
        view: *mut AnyObject,
        frame: Frame,
        hidden: bool,
        dark: Option<bool>,
    }

    pub struct NativeSidebarGlass {
        slot: Option<GlassView>,
        edge: GlassEdge,
    }

    impl Default for NativeSidebarGlass {
        fn default() -> Self {
            Self { slot: None, edge: GlassEdge::Left }
        }
    }

    impl NativeSidebarGlass {
        pub fn right() -> Self {
            Self { slot: None, edge: GlassEdge::Right }
        }

        pub fn sync(&mut self, width: f32, frame: &eframe::Frame, dark: bool) {
            self.sync_at(width, width, 0.0, frame, dark);
        }

        /// Sync a sliding panel: `visible_width` controls visibility, while
        /// `panel_width` and `x_offset` keep the glass at constant width and
        /// translate it with the panel.
        pub fn sync_at(
            &mut self,
            visible_width: f32,
            panel_width: f32,
            x_offset: f32,
            frame: &eframe::Frame,
            dark: bool,
        ) {
            if objc2::runtime::AnyClass::get("NSGlassEffectView").is_none() {
                return;
            }
            let Some(window) = frame.winit_window() else {
                return;
            };
            let Ok(handle) = HasWindowHandle::window_handle(window.as_ref()) else {
                return;
            };
            let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
                return;
            };

            unsafe {
                let egui_view = handle.ns_view.as_ptr() as *mut AnyObject;
                let ns_window: *mut AnyObject = msg_send![egui_view, window];
                if !ns_window.is_null() {
                    // The window background sits behind both egui and the
                    // native glass view, so it fills the whole window without
                    // covering the sidebar material.
                    let background: *mut AnyObject =
                        msg_send![objc2::class!(NSColor), windowBackgroundColor];
                    let _: () = msg_send![ns_window, setBackgroundColor:background];
                }
                let parent: *mut AnyObject = msg_send![egui_view, superview];
                if parent.is_null() {
                    return;
                }
                let base: NSRect = msg_send![egui_view, frame];
                let shown_width = if visible_width > 0.5 {
                    panel_width as f64 + UNDERLAP
                } else {
                    0.0
                };
                let x = match self.edge {
                    GlassEdge::Left => base.origin.x + x_offset as f64,
                    GlassEdge::Right => base.origin.x + base.size.width - shown_width,
                };
                let frame = Frame {
                    x,
                    y: base.origin.y,
                    width: shown_width,
                    height: base.size.height,
                };

                if self.slot.is_none() && visible_width > 0.5 {
                    let cls = objc2::class!(NSGlassEffectView);
                    let allocated: *mut AnyObject = msg_send![cls, alloc];
                    let rect = NSRect::new(
                        NSPoint::new(frame.x, frame.y),
                        NSSize::new(frame.width, frame.height),
                    );
                    let view: *mut AnyObject = msg_send![allocated, initWithFrame:rect];
                    let _: () = msg_send![view, setCornerRadius:0f64];
                    let _: () = msg_send![parent, addSubview:view positioned:-1isize relativeTo:egui_view];
                    self.slot = Some(GlassView {
                        view,
                        frame,
                        hidden: false,
                        dark: None,
                    });
                }

                let Some(glass) = self.slot.as_mut() else {
                    return;
                };
                if glass.frame != frame {
                    crate::logger::layout_log_throttled(
                        "glass-frame",
                        8,
                        format_args!(
                            "x={:.3} w={:.3} visible={:.3} x_offset={:.3} panel_w={:.3}",
                            frame.x, frame.width, visible_width, x_offset, panel_width
                        ),
                    );
                    let rect = NSRect::new(
                        NSPoint::new(frame.x, frame.y),
                        NSSize::new(frame.width, frame.height),
                    );
                    let _: () = msg_send![glass.view, setFrame:rect];
                    glass.frame = frame;
                }
                if glass.dark != Some(dark) {
                    let name = if dark {
                        c"NSAppearanceNameDarkAqua"
                    } else {
                        c"NSAppearanceNameAqua"
                    };
                    let name: *mut AnyObject =
                        msg_send![objc2::class!(NSString), stringWithUTF8String:name.as_ptr()];
                    let appearance: *mut AnyObject =
                        msg_send![objc2::class!(NSAppearance), appearanceNamed:name];
                    let _: () = msg_send![glass.view, setAppearance:appearance];
                    glass.dark = Some(dark);
                }
                let hidden = visible_width <= 0.5;
                if hidden != glass.hidden {
                    let _: () = msg_send![glass.view, setHidden:hidden];
                    glass.hidden = hidden;
                }
            }
        }
    }

    impl Drop for GlassView {
        fn drop(&mut self) {
            unsafe {
                let _: () = msg_send![self.view, removeFromSuperview];
                let _: () = msg_send![self.view, release];
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub struct NativeSidebarGlass;

#[cfg(not(target_os = "macos"))]
impl NativeSidebarGlass {
    pub fn right() -> Self {
        Self
    }

    pub fn sync(&mut self, _width: f32, _frame: &eframe::Frame, _dark: bool) {}
}

#[cfg(not(target_os = "macos"))]
impl Default for NativeSidebarGlass {
    fn default() -> Self {
        Self
    }
}

#[cfg(target_os = "macos")]
pub use macos::NativeSidebarGlass;
