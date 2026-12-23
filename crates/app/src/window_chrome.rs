//! Shared window chrome for Library and PDFWindow: traffic-light placement,
//! titlebar drag/zoom, and split hover lines. Keeps both views identical.

use egui::{Context, CursorIcon, Pos2, Rect, Sense, Ui, Vec2, ViewportCommand};

use crate::theme::{
    ACCENT, SPLIT_HIT_WIDTH, SPLIT_LINE_WIDTH, TITLEBAR_HEIGHT, TRAFFIC_LIGHTS_INSET,
};

/// Duration of the sidebar expand/collapse animation, in seconds.
pub const SIDEBAR_ANIMATION_DURATION: f32 = 0.2;

/// Eased width for a collapsible sidebar (left or right).
///
/// The logical open/closed state lives in the caller; this only animates the
/// rendered width toward `target` (0 when collapsed). Idempotent within a
/// single egui frame so multiple callers observe the same width.
#[derive(Clone, Copy, Debug)]
pub struct SidebarAnimation {
    current: f32,
    from: f32,
    target: f32,
    elapsed: f32,
    frame: Option<u64>,
    initialized: bool,
}

impl Default for SidebarAnimation {
    fn default() -> Self {
        Self {
            current: 0.0,
            from: 0.0,
            target: 0.0,
            elapsed: 0.0,
            frame: None,
            initialized: false,
        }
    }
}

impl SidebarAnimation {
    pub fn width(&mut self, ctx: &egui::Context, target: f32) -> f32 {
        let frame = ctx.cumulative_frame_nr();
        if self.frame == Some(frame) {
            return self.current;
        }
        self.frame = Some(frame);
        if !self.initialized {
            self.initialized = true;
            self.current = target;
            self.from = target;
            self.target = target;
            return target;
        }
        if (target - self.target).abs() > 0.01 {
            self.from = self.current;
            self.target = target;
            self.elapsed = 0.0;
        }
        if (self.current - self.target).abs() <= 0.01 {
            self.current = self.target;
            return self.current;
        }
        let dt = ctx.input(|input| input.stable_dt).min(0.05);
        self.elapsed += dt;
        let t = (self.elapsed / SIDEBAR_ANIMATION_DURATION).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - t).powi(3);
        self.current = self.from + (self.target - self.from) * eased;
        if t >= 1.0 {
            self.current = self.target;
        } else {
            ctx.request_repaint();
        }
        self.current
    }

    /// Adopt the target immediately, e.g. while the user drags the split handle.
    pub fn snap(&mut self, width: f32) {
        self.current = width;
        self.from = width;
        self.target = width;
        self.elapsed = 0.0;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitEdge {
    Left,
    Right,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_animation_eases_and_settles() {
        let ctx = egui::Context::default();
        let mut anim = SidebarAnimation::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
            predicted_dt: 1.0 / 60.0,
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw.clone(), |_| {});
        assert_eq!(anim.width(&ctx, 220.0), 220.0);
        output.textures_delta.clear();

        let mut previous = 220.0;
        let mut saw_intermediate = false;
        for _ in 0..20 {
            let mut output = ctx.run_ui(raw.clone(), |_| {});
            let width = anim.width(&ctx, 0.0);
            assert!(
                width <= previous + 0.01,
                "width must not grow while collapsing"
            );
            if width > 0.0 && width < 220.0 {
                saw_intermediate = true;
            }
            previous = width;
            output.textures_delta.clear();
        }
        assert!(saw_intermediate, "expected eased intermediate widths");
        assert_eq!(previous, 0.0);
    }

    #[test]
    fn sidebar_animation_is_frame_idempotent_and_snaps() {
        let ctx = egui::Context::default();
        let mut anim = SidebarAnimation::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
            predicted_dt: 1.0 / 60.0,
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw.clone(), |_| {});
        assert_eq!(anim.width(&ctx, 220.0), 220.0);
        assert_eq!(anim.width(&ctx, 0.0), 220.0);
        output.textures_delta.clear();

        let mut output = ctx.run_ui(raw.clone(), |_| {});
        let width = anim.width(&ctx, 0.0);
        assert!(width > 0.0 && width < 220.0, "expected eased width, got {width}");
        anim.snap(0.0);
        assert_eq!(anim.width(&ctx, 0.0), 0.0);
        output.textures_delta.clear();
    }
}

/// Place the native macOS traffic lights inside the shared 52pt titlebar row.
pub fn sync_traffic_lights(frame: &mut eframe::Frame, ctx: &Context) {
    frame.set_traffic_lights_position(
        ctx,
        egui::Rangef::new(0.0, TITLEBAR_HEIGHT),
        TRAFFIC_LIGHTS_INSET,
    );
}

/// Drag the native window from blank titlebar space, and double-click that
/// space to maximize/restore. `blank_rects` must exclude every interactive
/// control as well as the native traffic lights.
pub fn titlebar_gesture(
    ctx: &Context,
    ui: &mut Ui,
    id_salt: impl egui::AsIdSalt,
    blank_rects: &[Rect],
) {
    let id = ui.make_persistent_id(id_salt);
    for (index, &rect) in blank_rects.iter().enumerate() {
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            continue;
        }
        let response = ui.interact(rect, id.with(index), Sense::click_and_drag());
        if response.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if response.double_clicked() {
            let maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }
    }
}

/// 15pt hit strip with a 2pt accent hairline shown only on hover/drag.
/// Dragging updates `width_out` for either a left sidebar or a right inspector.
pub fn vertical_split(
    ui: &mut Ui,
    id_salt: impl egui::AsIdSalt,
    edge: SplitEdge,
    x: f32,
    root_rect: Rect,
    dragging: &mut bool,
    width_out: &mut f32,
    min: f32,
    max: f32,
) {
    let strip_rect = Rect::from_min_size(
        Pos2::new(x - SPLIT_HIT_WIDTH * 0.5, root_rect.min.y),
        Vec2::new(SPLIT_HIT_WIDTH, root_rect.height()),
    );
    let split = ui
        .interact(strip_rect, ui.make_persistent_id(id_salt), Sense::click_and_drag())
        .on_hover_cursor(CursorIcon::ResizeHorizontal);
    if split.drag_started() {
        *dragging = true;
    }
    if split.drag_stopped() {
        *dragging = false;
    }
    if split.dragged() {
        if let Some(pointer) = ui.ctx().input(|input| input.pointer.interact_pos()) {
            let width = match edge {
                SplitEdge::Left => pointer.x - root_rect.min.x,
                SplitEdge::Right => root_rect.max.x - pointer.x,
            };
            *width_out = width.clamp(min, max);
            ui.ctx().request_repaint();
        }
    }
    if split.hovered() || *dragging {
        let line_rect = Rect::from_min_size(
            Pos2::new(x - SPLIT_LINE_WIDTH * 0.5, root_rect.min.y),
            Vec2::new(SPLIT_LINE_WIDTH, root_rect.height()),
        );
        ui.painter().rect_filled(line_rect, 1.0, ACCENT);
    }
}
