//! egui-wgpu paint callback helpers.
//!
//! The shell draws PDF overlays through a batch of commands instead of one
//! hard-coded rectangle. Each command is converted into vertices, grouped by
//! blend mode, uploaded during `prepare`, and drawn inside egui's wgpu render
//! pass during `paint`.

// The batch builder is wired into the PDF canvas in the next migration phase.
#![allow(dead_code)]

use bytemuck::{Pod, Zeroable};
use egui::epaint::PaintCallbackInfo;
use egui::{Color32, Id, Pos2, Rect, Vec2};
use egui_wgpu::wgpu;
use egui_wgpu::{Callback, CallbackResources, CallbackTrait, ScreenDescriptor};
use wgpu::util::DeviceExt as _;
use std::borrow::Cow;
use std::collections::HashMap;

pub use egui_wgpu::wgpu::TextureFormat;

const SHADER: &str = r#"
struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) color: vec4<f32>,
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
}

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.position = vec4<f32>(in.position, 0.0, 1.0);
    out.color = in.color;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return in.color;
}
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PaintBlendMode {
    Alpha,
    Multiply,
}

#[derive(Clone, Debug)]
pub enum PaintCommand {
    Quad {
        rect: Rect,
        color: Color32,
        blend: PaintBlendMode,
    },
    Polygon {
        points: Vec<Pos2>,
        color: Color32,
        blend: PaintBlendMode,
    },
    Polyline {
        points: Vec<Pos2>,
        width: f32,
        color: Color32,
        blend: PaintBlendMode,
    },
}

#[derive(Clone, Debug, Default)]
pub struct PaintBatch {
    commands: Vec<PaintCommand>,
}

impl PaintBatch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    pub fn quad(mut self, rect: Rect, color: Color32, blend: PaintBlendMode) -> Self {
        self.commands.push(PaintCommand::Quad { rect, color, blend });
        self
    }

    pub fn polygon(mut self, points: Vec<Pos2>, color: Color32, blend: PaintBlendMode) -> Self {
        if points.len() >= 3 {
            self.commands.push(PaintCommand::Polygon { points, color, blend });
        }
        self
    }

    pub fn polyline(
        mut self,
        points: Vec<Pos2>,
        width: f32,
        color: Color32,
        blend: PaintBlendMode,
    ) -> Self {
        if points.len() >= 2 && width > 0.0 {
            self.commands.push(PaintCommand::Polyline {
                points,
                width,
                color,
                blend,
            });
        }
        self
    }

    fn vertices(&self, screen_size_points: Vec2) -> HashMap<PaintBlendMode, Vec<PaintVertex>> {
        let mut grouped = HashMap::new();
        for command in &self.commands {
            let (points, color, blend) = match command {
                PaintCommand::Quad { rect, color, blend } => {
                    (
                        vec![
                            rect.left_top(),
                            rect.right_top(),
                            rect.right_bottom(),
                            rect.left_bottom(),
                        ],
                        *color,
                        *blend,
                    )
                }
                PaintCommand::Polygon { points, color, blend } => {
                    (points.clone(), *color, *blend)
                }
                PaintCommand::Polyline {
                    points,
                    width,
                    color,
                    blend,
                } => {
                    let segments = polyline_quads(points, *width);
                    let vertices = grouped.entry(*blend).or_insert_with(Vec::new);
                    for quad in segments {
                        push_quad(vertices, &quad, color, screen_size_points);
                    }
                    continue;
                }
            };

            let vertices = grouped.entry(blend).or_insert_with(Vec::new);
            match command {
                PaintCommand::Quad { .. } => push_quad(vertices, &points, &color, screen_size_points),
                PaintCommand::Polygon { .. } => {
                    for index in 1..points.len().saturating_sub(1) {
                        push_triangle(
                            vertices,
                            points[0],
                            points[index],
                            points[index + 1],
                            &color,
                            screen_size_points,
                        );
                    }
                }
                PaintCommand::Polyline { .. } => unreachable!(),
            }
        }
        grouped
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PaintVertex {
    position: [f32; 2],
    color: [f32; 4],
}

#[derive(Clone)]
struct DrawRange {
    blend: PaintBlendMode,
    buffer: wgpu::Buffer,
    vertex_count: u32,
}

struct PreparedBatch {
    draws: Vec<DrawRange>,
}

struct Pipelines {
    alpha: wgpu::RenderPipeline,
    multiply: wgpu::RenderPipeline,
}

struct PaintResources {
    pipelines: HashMap<TextureFormat, Pipelines>,
    batches: HashMap<u64, PreparedBatch>,
}

impl PaintResources {
    fn new(device: &wgpu::Device) -> Self {
        Self {
            pipelines: HashMap::new(),
            batches: HashMap::new(),
        }
        .with_device(device, wgpu::TextureFormat::Rgba8Unorm)
    }

    fn with_device(mut self, device: &wgpu::Device, format: TextureFormat) -> Self {
        self.ensure_pipeline(device, format);
        self
    }

    fn ensure_pipeline(&mut self, device: &wgpu::Device, format: TextureFormat) {
        if self.pipelines.contains_key(&format) {
            return;
        }
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("arc_pdf_overlay_shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(SHADER)),
        });
        let buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<PaintVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 0,
                    shader_location: 0,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: std::mem::size_of::<[f32; 2]>() as u64,
                    shader_location: 1,
                },
            ],
        })];

        let make_pipeline = |label: &'static str, blend: wgpu::BlendState| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };

        self.pipelines.insert(
            format,
            Pipelines {
                alpha: make_pipeline("arc_pdf_overlay_alpha", alpha_blend()),
                multiply: make_pipeline("arc_pdf_overlay_multiply", multiply_blend()),
            },
        );
    }

    fn pipeline(&self, format: TextureFormat, blend: PaintBlendMode) -> Option<&wgpu::RenderPipeline> {
        let pipelines = self.pipelines.get(&format)?;
        Some(match blend {
            PaintBlendMode::Alpha => &pipelines.alpha,
            PaintBlendMode::Multiply => &pipelines.multiply,
        })
    }

    fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: u64,
        format: TextureFormat,
        groups: HashMap<PaintBlendMode, Vec<PaintVertex>>,
    ) {
        self.ensure_pipeline(device, format);
        let mut draws = Vec::new();
        for (blend, vertices) in groups {
            if vertices.is_empty() {
                continue;
            }
            let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("arc_pdf_overlay_vertices"),
                contents: bytemuck::cast_slice(&vertices),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            });
            let _ = queue;
            draws.push(DrawRange {
                blend,
                buffer,
                vertex_count: vertices.len() as u32,
            });
        }
        self.batches.insert(id, PreparedBatch { draws });
    }

    fn clear(&mut self, id: u64) {
        self.batches.remove(&id);
    }
}

struct BatchCallback {
    id: u64,
    rect: Rect,
    batch: PaintBatch,
    target_format: TextureFormat,
    tag: &'static str,
}

impl BatchCallback {
    fn new(
        id: u64,
        rect: Rect,
        batch: PaintBatch,
        target_format: TextureFormat,
        tag: &'static str,
    ) -> Self {
        Self {
            id,
            rect,
            batch,
            target_format,
            tag,
        }
    }
}

fn log_viewport_throttled(args: std::fmt::Arguments<'_>) {
    crate::logger::selection_log_throttled(250, args);
}

impl CallbackTrait for BatchCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen_descriptor: &ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        callback_resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let screen_size_points = Vec2::new(
            screen_descriptor.size_in_pixels[0] as f32 / screen_descriptor.pixels_per_point,
            screen_descriptor.size_in_pixels[1] as f32 / screen_descriptor.pixels_per_point,
        );
        log_viewport_throttled(format_args!(
            "prepare tag={} id={} rect={:?} screen_size_points={:?} ppp={}",
            self.tag,
            self.id,
            self.rect,
            screen_size_points,
            screen_descriptor.pixels_per_point
        ));
        if screen_size_points.x <= 0.0 || screen_size_points.y <= 0.0 {
            return Vec::new();
        }
        let groups = self.batch.vertices(screen_size_points);
        if groups.is_empty() {
            if let Some(resources) = callback_resources.get_mut::<PaintResources>() {
                resources.clear(self.id);
            }
            return Vec::new();
        }
        let resources = callback_resources
            .entry::<PaintResources>()
            .or_insert_with(|| PaintResources::new(device));
        resources.upload(
            device,
            queue,
            self.id,
            self.target_format,
            groups,
        );
        Vec::new()
    }

    fn paint(
        &self,
        info: PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        callback_resources: &CallbackResources,
    ) {
        // `BatchCallback::prepare` emits vertices in full-screen NDC, but
        // egui_wgpu sets the render-pass viewport to `info.viewport` (the
        // callback's `rect`, i.e. the page rect). Reset the viewport to the
        // full screen so screen-point coordinates are not squeezed/shifted
        // into the page rect; the scissor rect from `info.clip_rect` still
        // clips the overlay to the page.
        render_pass.set_viewport(
            0.0,
            0.0,
            info.screen_size_px[0] as f32,
            info.screen_size_px[1] as f32,
            0.0,
            1.0,
        );
        log_viewport_throttled(format_args!(
            "paint tag={} id={} viewport={:?} clip={:?} screen_size_px={:?} ppp={}",
            self.tag,
            self.id,
            info.viewport,
            info.clip_rect,
            info.screen_size_px,
            info.pixels_per_point
        ));
        let Some(resources) = callback_resources.get::<PaintResources>() else {
            return;
        };
        let Some(batch) = resources.batches.get(&self.id) else {
            return;
        };
        for draw in &batch.draws {
            let Some(pipeline) = resources.pipeline(self.target_format, draw.blend) else {
                continue;
            };
            render_pass.set_pipeline(pipeline);
            render_pass.set_vertex_buffer(0, draw.buffer.slice(..));
            render_pass.draw(0..draw.vertex_count, 0..1);
        }
    }
}

/// Register GPU resources once eframe has created the wgpu backend.
pub fn install(cc: &eframe::CreationContext<'_>) -> TextureFormat {
    let state = cc
        .wgpu_render_state
        .clone()
        .expect("eframe must run with the wgpu renderer");
    let format = state.target_format;
    let resources = PaintResources::new(&state.device).with_device(&state.device, format);
    state.renderer.write().callback_resources.insert(resources);
    format
}

/// Submit a batch of overlay commands into the current egui frame.
pub fn paint_batch(
    ui: &mut egui::Ui,
    id: Id,
    rect: Rect,
    batch: PaintBatch,
    target_format: TextureFormat,
    tag: &'static str,
) {
    if batch.is_empty() {
        return;
    }
    let callback = BatchCallback::new(id.value(), rect, batch, target_format, tag);
    ui.painter().add(Callback::new_paint_callback(rect, callback));
}

fn alpha_blend() -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::SrcAlpha,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
    }
}

fn multiply_blend() -> wgpu::BlendState {
    wgpu::BlendState {
        // src_color * dst_color + 0 * dst_color.
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Dst,
            dst_factor: wgpu::BlendFactor::Zero,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::DstAlpha,
            dst_factor: wgpu::BlendFactor::Zero,
            operation: wgpu::BlendOperation::Add,
        },
    }
}

fn rgba(color: &Color32) -> [f32; 4] {
    let [r, g, b, a] = color.to_array();
    [
        r as f32 / 255.0,
        g as f32 / 255.0,
        b as f32 / 255.0,
        a as f32 / 255.0,
    ]
}

fn to_ndc(point: Pos2, screen_size_points: Vec2) -> [f32; 2] {
    [
        point.x / screen_size_points.x * 2.0 - 1.0,
        1.0 - point.y / screen_size_points.y * 2.0,
    ]
}

fn push_triangle(
    out: &mut Vec<PaintVertex>,
    a: Pos2,
    b: Pos2,
    c: Pos2,
    color: &Color32,
    screen_size_points: Vec2,
) {
    let rgba = rgba(color);
    for point in [a, b, c] {
        out.push(PaintVertex {
            position: to_ndc(point, screen_size_points),
            color: rgba,
        });
    }
}

fn push_quad(
    out: &mut Vec<PaintVertex>,
    quad: &[Pos2],
    color: &Color32,
    screen_size_points: Vec2,
) {
    if quad.len() != 4 {
        return;
    }
    push_triangle(out, quad[0], quad[1], quad[2], color, screen_size_points);
    push_triangle(out, quad[0], quad[2], quad[3], color, screen_size_points);
}

fn polyline_quads(points: &[Pos2], width: f32) -> Vec<Vec<Pos2>> {
    let mut quads = Vec::new();
    for pair in points.windows(2) {
        let (p0, p1) = (pair[0], pair[1]);
        let dx = p1.x - p0.x;
        let dy = p1.y - p0.y;
        let length = (dx * dx + dy * dy).sqrt();
        if length <= f32::EPSILON {
            continue;
        }
        let nx = -dy / length * width * 0.5;
        let ny = dx / length * width * 0.5;
        quads.push(vec![
            pos2(p0.x + nx, p0.y + ny),
            pos2(p1.x + nx, p1.y + ny),
            pos2(p1.x - nx, p1.y - ny),
            pos2(p0.x - nx, p0.y - ny),
        ]);
    }
    quads
}

fn pos2(x: f32, y: f32) -> Pos2 {
    Pos2 { x, y }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_collects_multiple_commands() {
        let rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(10.0, 10.0));
        let batch = PaintBatch::new()
            .quad(rect, Color32::YELLOW, PaintBlendMode::Multiply)
            .polyline(
                vec![pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(10.0, 10.0)],
                2.0,
                Color32::RED,
                PaintBlendMode::Alpha,
            );
        let groups = batch.vertices(Vec2::new(100.0, 100.0));
        assert_eq!(groups.get(&PaintBlendMode::Multiply).unwrap().len(), 6);
        assert_eq!(groups.get(&PaintBlendMode::Alpha).unwrap().len(), 12);
    }

    #[test]
    fn multiply_blend_uses_dst_zero_add() {
        let blend = multiply_blend();
        assert_eq!(blend.color.src_factor, wgpu::BlendFactor::Dst);
        assert_eq!(blend.color.dst_factor, wgpu::BlendFactor::Zero);
        assert_eq!(blend.color.operation, wgpu::BlendOperation::Add);
    }

    #[test]
    fn ndc_vertices_require_full_screen_viewport() {
        // `to_ndc` maps absolute screen points into [-1, 1] over the full
        // screen; a page-sized viewport would squeeze and offset them.
        let screen = Vec2::new(1280.0, 860.0);
        let point = pos2(320.0, 220.0);
        let ndc = to_ndc(point, screen);
        let mapped_x = (ndc[0] + 1.0) * 0.5 * screen.x;
        let mapped_y = (1.0 - ndc[1]) * 0.5 * screen.y;
        assert!((mapped_x - point.x).abs() < 1e-3);
        assert!((mapped_y - point.y).abs() < 1e-3);
    }
}
