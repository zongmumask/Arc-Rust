//! Per-window frame persistence, matching old GPUI
//! `crates/shell/src/window_state.rs`. Library and PDFWindow keep independent
//! positions and sizes in `Arc PDF/window_state.json`, so the single egui
//! native window can restore the right frame for whichever view is active.

use egui::{Context, Pos2, Vec2, ViewportCommand};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use std::{env, fs, path::PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Frame {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl Frame {
    fn close_enough(self, other: Self) -> bool {
        (self.x - other.x).abs() < 2.0
            && (self.y - other.y).abs() < 2.0
            && (self.width - other.width).abs() < 2.0
            && (self.height - other.height).abs() < 2.0
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Store {
    library: Option<Frame>,
    pdf: Option<Frame>,
    // Preserved from the old GPUI store so upgrading does not drop them.
    #[serde(default)]
    settings: Option<Frame>,
    #[serde(default)]
    batch: Option<Frame>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowFrameKey {
    Library,
    Pdf,
}

fn store_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let base = env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base =
        env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"));
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let base = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")));
    base.map(|dir| dir.join("Arc PDF").join("window_state.json"))
}

pub fn path() -> Option<PathBuf> {
    store_path()
}

fn load() -> Store {
    let Some(path) = store_path() else {
        return Store::default();
    };
    let Ok(text) = fs::read_to_string(path) else {
        return Store::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn save(store: &Store) {
    let Some(path) = store_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(store) {
        let _ = fs::write(path, text);
    }
}

fn frame(key: WindowFrameKey) -> Option<Frame> {
    let store = load();
    match key {
        WindowFrameKey::Library => store.library,
        WindowFrameKey::Pdf => store.pdf,
    }
}

pub fn initial_frame(key: WindowFrameKey) -> Option<(Pos2, Vec2)> {
    let frame = frame(key)?;
    if !frame.x.is_finite()
        || !frame.y.is_finite()
        || !frame.width.is_finite()
        || !frame.height.is_finite()
        || frame.width <= 0.0
        || frame.height <= 0.0
    {
        return None;
    }
    Some((
        Pos2::new(frame.x, frame.y),
        Vec2::new(frame.width, frame.height),
    ))
}

fn current_frame(ctx: &Context) -> Option<Frame> {
    let maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));
    let fullscreen = ctx.input(|input| input.viewport().fullscreen.unwrap_or(false));
    if maximized || fullscreen {
        return None;
    }
    let viewport = ctx.input(|input| input.viewport().clone());
    let (Some(outer), Some(inner)) = (viewport.outer_rect, viewport.inner_rect) else {
        return None;
    };
    let current = Frame {
        x: outer.min.x,
        y: outer.min.y,
        width: inner.width(),
        height: inner.height(),
    };
    if !current.x.is_finite()
        || !current.y.is_finite()
        || !current.width.is_finite()
        || !current.height.is_finite()
        || current.width <= 0.0
        || current.height <= 0.0
    {
        return None;
    }
    Some(current)
}

fn remember(ctx: &Context, key: WindowFrameKey) {
    let Some(current) = current_frame(ctx) else {
        return;
    };
    if frame(key) == Some(current) {
        return;
    }
    let mut store = load();
    match key {
        WindowFrameKey::Library => store.library = Some(current),
        WindowFrameKey::Pdf => store.pdf = Some(current),
    }
    save(&store);
}

/// Keeps the native window frame in sync with the active view. A pending
/// restore suppresses `remember` until the OS reports the requested geometry,
/// so a mode switch cannot overwrite the newly restored frame with stale data.
pub struct WindowFrameSync {
    mode: WindowFrameKey,
    applied: bool,
    pending: Option<(Frame, Instant)>,
    retries: u8,
}

impl WindowFrameSync {
    pub fn new(mode: WindowFrameKey) -> Self {
        Self {
            mode,
            applied: false,
            pending: None,
            retries: 0,
        }
    }

    pub fn sync(&mut self, ctx: &Context, frame: &eframe::Frame, mode: WindowFrameKey) {
        if !self.applied {
            self.restore(ctx, frame, mode);
            self.applied = true;
            return;
        }
        if mode != self.mode {
            remember(ctx, self.mode);
            self.restore(ctx, frame, mode);
            return;
        }
        if let Some((target, at)) = self.pending {
            let settled = current_frame(ctx).is_some_and(|current| current.close_enough(target))
                || at.elapsed() > Duration::from_secs(2);
            if settled {
                self.pending = None;
                self.retries = 0;
            } else if self.retries > 0 {
                // macOS applies `request_inner_size` asynchronously; repeat the
                // request for a few frames so a transient rejection is harmless.
                self.retries -= 1;
                self.apply_geometry(ctx, frame, target);
            }
            return;
        }
        remember(ctx, mode);
    }

    fn restore(&mut self, ctx: &Context, frame: &eframe::Frame, mode: WindowFrameKey) {
        self.mode = mode;
        if let Some((pos, size)) = initial_frame(mode) {
            let target = Frame {
                x: pos.x,
                y: pos.y,
                width: size.x,
                height: size.y,
            };
            self.apply_geometry(ctx, frame, target);
            self.pending = Some((target, Instant::now()));
            self.retries = 3;
        } else {
            self.pending = None;
            self.retries = 0;
        }
    }

    fn apply_geometry(&self, ctx: &Context, frame: &eframe::Frame, target: Frame) {
        // Set the native window directly as well as through egui commands:
        // `ViewportCommand::InnerSize` is async on macOS and can be swallowed.
        if let Some(window) = frame.winit_window() {
            let ppp = ctx.zoom_factor() * window.scale_factor() as f32;
            window.set_outer_position(winit::dpi::PhysicalPosition::new(
                target.x * ppp,
                target.y * ppp,
            ));
            let _ = window.request_inner_size(winit::dpi::PhysicalSize::new(
                target.width.max(1.0) * ppp,
                target.height.max(1.0) * ppp,
            ));
        }
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(Pos2::new(
            target.x, target.y,
        )));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(
            target.width, target.height,
        )));
    }
}
