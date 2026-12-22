//! Shared window chrome for Library and PDFWindow: traffic-light placement,
//! titlebar drag/zoom, and split hover lines. Keeps both views identical.

use egui::{Context, CursorIcon, Pos2, Rect, Sense, Ui, Vec2, ViewportCommand};

use crate::theme::{
    ACCENT, SPLIT_HIT_WIDTH, SPLIT_LINE_WIDTH, TITLEBAR_HEIGHT, TRAFFIC_LIGHTS_INSET,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitEdge {
    Left,
    Right,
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
