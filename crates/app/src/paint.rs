// The batch builder is wired into the PDF canvas in the next migration phase.
#![allow(dead_code)]

use bytemuck::{Pod, Zeroable};
use egui::epaint::PaintCallbackInfo;
use egui::{Color32, Id, Pos2, Rect, Vec2};
use egui_wgpu::wgpu;
use egui_wgpu::{Callback, CallbackResources, CallbackTrait, ScreenDescriptor};
use wgpu::util::DeviceExt as _;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use egui::mutex::RwLock;
use std::sync::{Arc, OnceLock};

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

/// Textured overlay shader for /AP annotation appearances. The multiply
/// variant returns premultiplied RGB so transparent texels leave the page
/// unchanged: `dst * src.rgb * src.a + dst * (1 - src.a)`.
const TEXTURED_SHADER: &str = r#"
struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
}

@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.position = vec4<f32>(in.position, 0.0, 1.0);
    out.color = in.color;
    out.uv = in.uv;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return textureSample(tex, samp, in.uv) * in.color;
}

@fragment
fn fs_multiply(in: VertexOutput) -> @location(0) vec4<f32> {
    let c = textureSample(tex, samp, in.uv) * in.color;
    return vec4<f32>(c.rgb * c.a, c.a);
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
    Texture {
        rect: Rect,
        key: u64,
        rgba: Arc<Vec<u8>>,
        width: usize,
        height: usize,
        blend: PaintBlendMode,
    },
}

#[derive(Clone, Debug, Default)]
pub struct PaintBatch {
    commands: Vec<PaintCommand>,
    textures: HashMap<u64, (Arc<Vec<u8>>, usize, usize)>,
}

impl PaintBatch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Adds a textured quad for an annotation /AP bitmap. `key` must uniquely
    /// identify the image content so cached GPU textures stay valid.
    pub fn texture(
        mut self,
        rect: Rect,
        key: u64,
        rgba: Arc<Vec<u8>>,
        width: usize,
        height: usize,
        blend: PaintBlendMode,
    ) -> Self {
        if width == 0 || height == 0 || rgba.len() < width * height * 4 {
            return self;
        }
        self.textures.insert(key, (rgba.clone(), width, height));
        self.commands.push(PaintCommand::Texture {
            rect,
            key,
            rgba,
            width,
            height,
            blend,
        });
        self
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

    fn groups(&self, screen_size_points: Vec2) -> Vec<DrawGroup> {
        let mut solid: HashMap<PaintBlendMode, Vec<PaintVertex>> = HashMap::new();
        let mut groups = Vec::new();
        for command in &self.commands {
            match command {
                PaintCommand::Texture {
                    rect,
                    key,
                    blend,
                    ..
                } => {
                    let mut vertices = Vec::with_capacity(6);
                    push_textured_quad(&mut vertices, *rect, screen_size_points);
                    groups.push(DrawGroup {
                        blend: *blend,
                        vertices,
                        texture: Some(*key),
                    });
                }
                PaintCommand::Quad { rect, color, blend } => {
                    let points = [
                        rect.left_top(),
                        rect.right_top(),
                        rect.right_bottom(),
                        rect.left_bottom(),
                    ];
                    push_quad(
                        solid.entry(*blend).or_default(),
                        &points,
                        color,
                        screen_size_points,
                    );
                }
                PaintCommand::Polygon { points, color, blend } => {
                    let out = solid.entry(*blend).or_default();
                    for index in 1..points.len().saturating_sub(1) {
                        push_triangle(
                            out,
                            points[0],
                            points[index],
                            points[index + 1],
                            color,
                            screen_size_points,
                        );
                    }
                }
                PaintCommand::Polyline {
                    points,
                    width,
                    color,
                    blend,
                } => {
                    let out = solid.entry(*blend).or_default();
                    for triangle in polyline_triangles(points, *width) {
                        push_triangle(
                            out,
                            triangle[0],
                            triangle[1],
                            triangle[2],
                            color,
                            screen_size_points,
                        );
                    }
                }
            }
        }
        for (blend, vertices) in solid {
            groups.push(DrawGroup {
                blend,
                vertices,
                texture: None,
            });
        }
        groups
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PaintVertex {
    position: [f32; 2],
    color: [f32; 4],
    uv: [f32; 2],
}

struct DrawGroup {
    blend: PaintBlendMode,
    vertices: Vec<PaintVertex>,
    texture: Option<u64>,
}

#[derive(Clone)]
struct DrawRange {
    blend: PaintBlendMode,
    buffer: wgpu::Buffer,
    vertex_count: u32,
    texture: Option<u64>,
}

struct PreparedBatch {
    draws: Vec<DrawRange>,
}

struct Pipelines {
    alpha: wgpu::RenderPipeline,
    multiply: wgpu::RenderPipeline,
    textured_alpha: wgpu::RenderPipeline,
    textured_multiply: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

struct WgpuContext {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Arc<RwLock<egui_wgpu::Renderer>>,
}

static WGPU_CONTEXT: OnceLock<WgpuContext> = OnceLock::new();

struct PaintResources {
    pipelines: HashMap<TextureFormat, Pipelines>,
    batches: HashMap<u64, PreparedBatch>,
    textures: HashMap<u64, (wgpu::Texture, wgpu::BindGroup)>,
    blur: Option<BlurResources>,
    blur_source: Option<(wgpu::Texture, [u32; 2])>,
}

impl PaintResources {
    fn new(device: &wgpu::Device, format: TextureFormat) -> Self {
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("arc_pdf_overlay_tex_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("arc_pdf_overlay_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            pipelines: HashMap::new(),
            batches: HashMap::new(),
            textures: HashMap::new(),
            blur: None,
            blur_source: None,
        }
        .with_device(device, format, &bind_group_layout, &sampler)
    }

    fn with_device(
        mut self,
        device: &wgpu::Device,
        format: TextureFormat,
        bind_group_layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
    ) -> Self {
        self.ensure_pipeline(device, format, bind_group_layout, sampler);
        self
    }

    fn ensure_pipeline(
        &mut self,
        device: &wgpu::Device,
        format: TextureFormat,
        bind_group_layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
    ) {
        if self.pipelines.contains_key(&format) {
            return;
        }
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("arc_pdf_overlay_shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(SHADER)),
        });
        let textured = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("arc_pdf_overlay_textured_shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(TEXTURED_SHADER)),
        });
        let vertex_layout = wgpu::VertexBufferLayout {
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
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: std::mem::size_of::<[f32; 2]>() as u64
                        + std::mem::size_of::<[f32; 4]>() as u64,
                    shader_location: 2,
                },
            ],
        };
        let buffers = [Some(vertex_layout.clone())];

        let make_pipeline = |label: &'static str,
                             module: &wgpu::ShaderModule,
                             entry: &'static str,
                             layout: Option<&wgpu::PipelineLayout>,
                             blend: wgpu::BlendState| {
            let descriptor = wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout,
                vertex: wgpu::VertexState {
                    module,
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
                    module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            };
            device.create_render_pipeline(&descriptor)
        };

        let textured_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("arc_pdf_overlay_tex_pipeline_layout"),
            bind_group_layouts: &[Some(bind_group_layout)],
            immediate_size: 0,
        });
        // Premultiplied source multiplied by destination, plus destination
        // wherever the appearance texel is transparent.
        let premultiplied_multiply = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Dst,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::DstAlpha,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
        };

        self.pipelines.insert(
            format,
            Pipelines {
                alpha: make_pipeline("arc_pdf_overlay_alpha", &shader, "fs_main", None, alpha_blend()),
                multiply: make_pipeline(
                    "arc_pdf_overlay_multiply",
                    &shader,
                    "fs_main",
                    None,
                    multiply_blend(),
                ),
                textured_alpha: make_pipeline(
                    "arc_pdf_overlay_tex_alpha",
                    &textured,
                    "fs_main",
                    Some(&textured_layout),
                    alpha_blend(),
                ),
                textured_multiply: make_pipeline(
                    "arc_pdf_overlay_tex_multiply",
                    &textured,
                    "fs_multiply",
                    Some(&textured_layout),
                    premultiplied_multiply,
                ),
                bind_group_layout: bind_group_layout.clone(),
                sampler: sampler.clone(),
            },
        );
    }

    fn pipeline(
        &self,
        format: TextureFormat,
        blend: PaintBlendMode,
        textured: bool,
    ) -> Option<&wgpu::RenderPipeline> {
        let pipelines = self.pipelines.get(&format)?;
        Some(match (textured, blend) {
            (false, PaintBlendMode::Alpha) => &pipelines.alpha,
            (false, PaintBlendMode::Multiply) => &pipelines.multiply,
            (true, PaintBlendMode::Alpha) => &pipelines.textured_alpha,
            (true, PaintBlendMode::Multiply) => &pipelines.textured_multiply,
        })
    }

    fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: u64,
        format: TextureFormat,
        groups: Vec<DrawGroup>,
        textures: &HashMap<u64, (Arc<Vec<u8>>, usize, usize)>,
    ) {
        let Some(pipelines) = self.pipelines.get(&format) else {
            return;
        };
        let mut draws = Vec::new();
        for group in groups {
            if group.vertices.is_empty() {
                continue;
            }
            let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("arc_pdf_overlay_vertices"),
                contents: bytemuck::cast_slice(&group.vertices),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            });
            if let Some(key) = group.texture {
                if !self.textures.contains_key(&key) {
                    if let Some((rgba, width, height)) = textures.get(&key) {
                        let texture = device.create_texture(&wgpu::TextureDescriptor {
                            label: Some("arc_pdf_annotation_appearance"),
                            size: wgpu::Extent3d {
                                width: *width as u32,
                                height: *height as u32,
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: wgpu::TextureFormat::Rgba8Unorm,
                            usage: wgpu::TextureUsages::TEXTURE_BINDING
                                | wgpu::TextureUsages::COPY_DST,
                            view_formats: &[],
                        });
                        queue.write_texture(
                            wgpu::TexelCopyTextureInfo {
                                texture: &texture,
                                mip_level: 0,
                                origin: wgpu::Origin3d::ZERO,
                                aspect: wgpu::TextureAspect::All,
                            },
                            rgba,
                            wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some((*width * 4) as u32),
                                rows_per_image: None,
                            },
                            wgpu::Extent3d {
                                width: *width as u32,
                                height: *height as u32,
                                depth_or_array_layers: 1,
                            },
                        );
                        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("arc_pdf_annotation_appearance_bg"),
                            layout: &pipelines.bind_group_layout,
                            entries: &[
                                wgpu::BindGroupEntry {
                                    binding: 0,
                                    resource: wgpu::BindingResource::TextureView(&view),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 1,
                                    resource: wgpu::BindingResource::Sampler(&pipelines.sampler),
                                },
                            ],
                        });
                        self.textures.insert(key, (texture, bind_group));
                    }
                }
            }
            draws.push(DrawRange {
                blend: group.blend,
                buffer,
                vertex_count: group.vertices.len() as u32,
                texture: group.texture,
            });
        }
        self.batches.insert(id, PreparedBatch { draws });
        // Annotation /AP textures are re-rendered at each settled zoom scale;
        // drop GPU textures no longer referenced by any prepared batch.
        let mut used = HashSet::new();
        for batch in self.batches.values() {
            for draw in &batch.draws {
                if let Some(key) = draw.texture {
                    used.insert(key);
                }
            }
        }
        self.textures.retain(|key, _| used.contains(key));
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
        let groups = self.batch.groups(screen_size_points);
        if groups.is_empty() {
            if let Some(resources) = callback_resources.get_mut::<PaintResources>() {
                resources.clear(self.id);
            }
            return Vec::new();
        }
        let resources = callback_resources
            .entry::<PaintResources>()
            .or_insert_with(|| PaintResources::new(device, self.target_format));
        resources.upload(
            device,
            queue,
            self.id,
            self.target_format,
            groups,
            &self.batch.textures,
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
            let Some(pipeline) =
                resources.pipeline(self.target_format, draw.blend, draw.texture.is_some())
            else {
                continue;
            };
            render_pass.set_pipeline(pipeline);
            if let Some(key) = draw.texture {
                if let Some((_, bind_group)) = resources.textures.get(&key) {
                    render_pass.set_bind_group(0, bind_group, &[]);
                }
            }
            render_pass.set_vertex_buffer(0, draw.buffer.slice(..));
            render_pass.draw(0..draw.vertex_count, 0..1);
        }
    }
}

pub fn install(cc: &eframe::CreationContext<'_>) -> TextureFormat {
    let state = cc
        .wgpu_render_state
        .clone()
        .expect("eframe must run with the wgpu renderer");
    let format = state.target_format;
    let resources = PaintResources::new(&state.device, format);
    state.renderer.write().callback_resources.insert(resources);
    let _ = WGPU_CONTEXT.set(WgpuContext {
        device: state.device.clone(),
        queue: state.queue.clone(),
        renderer: state.renderer.clone(),
    });
    format
}

/// Caches the wgpu texture behind an egui `TextureId` so the blur callback can
/// sample it without holding the egui renderer lock during `prepare`.
pub fn cache_blur_source(texture_id: egui::TextureId) -> bool {
    let Some(ctx) = WGPU_CONTEXT.get() else {
        return false;
    };
    let Some(texture) = ctx
        .renderer
        .read()
        .texture(&texture_id)
        .and_then(|t| t.texture.clone())
    else {
        return false;
    };
    let size = texture.size();
    let mut renderer = ctx.renderer.write();
    let Some(resources) = renderer.callback_resources.get_mut::<PaintResources>() else {
        return false;
    };
    resources.blur_source = Some((texture, [size.width, size.height]));
    true
}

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

/// Downsampled separable Gaussian blur for popover backdrops. Pass 0 performs
/// a low-pass box downsample + horizontal Gaussian into a quarter-resolution
/// target; pass 1 runs the vertical Gaussian. Pre-filtering before sparse
/// sampling avoids the periodic grid aliasing of thin PDF text.
const BLUR_PASS_SHADER: &str = r#"
struct BlurUniforms {
  tint: vec4<f32>,
  src_origin_px: vec2<f32>,
  src_size_px: vec2<f32>,
  blur_origin_px: vec2<f32>,
  blur_size_px: vec2<f32>,
  popover_origin_px: vec2<f32>,
  popover_size_px: vec2<f32>,
  direction: vec2<f32>,
  sigma: f32,
  radius_px: f32,
  reveal: f32,
  shadow_sigma_px: f32,
  shadow_alpha: f32,
  _pad2: f32,
};

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_samp: sampler;
@group(0) @binding(2) var<uniform> u: BlurUniforms;

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
  var pos = array<vec2<f32>, 3>(
    vec2<f32>(-1.0, -1.0),
    vec2<f32>(3.0, -1.0),
    vec2<f32>(-1.0, 3.0)
  );
  return vec4<f32>(pos[idx], 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
  let uv = pos.xy / max(u.blur_size_px * 0.25, vec2<f32>(1.0));
  let screen_px = u.blur_origin_px + uv * u.blur_size_px;
  let step = u.sigma * 0.25;
  var sum = vec4<f32>(0.0);
  var total = 0.0;
  for (var k = -6; k <= 6; k = k + 1) {
    let fk = f32(k);
    let w = exp(-0.03125 * fk * fk);
    let offset = u.direction * fk * step;
    var sample_uv: vec2<f32>;
    if (u.direction.x > 0.5) {
      // Vertical 2-tap box pre-filter suppresses text lines before the
      // horizontal Gaussian, which is the source of the grid aliasing.
      let base = vec2<f32>(screen_px.x + offset.x, screen_px.y) - u.src_origin_px;
      let s0 = (base + vec2<f32>(0.0, -step * 0.5)) / max(u.src_size_px, vec2<f32>(1.0));
      let s1 = (base + vec2<f32>(0.0, step * 0.5)) / max(u.src_size_px, vec2<f32>(1.0));
      let a = textureSample(src_tex, src_samp, clamp(s0, vec2<f32>(0.0), vec2<f32>(1.0)));
      let b = textureSample(src_tex, src_samp, clamp(s1, vec2<f32>(0.0), vec2<f32>(1.0)));
      sum = sum + (a + b) * (0.5 * w);
    } else {
      sample_uv = uv + offset / max(u.blur_size_px, vec2<f32>(1.0));
      sum = sum + textureSample(src_tex, src_samp, clamp(sample_uv, vec2<f32>(0.0), vec2<f32>(1.0))) * w;
    }
    total = total + w;
  }
  return sum / total;
}
"#;

const BLUR_COMPOSITE_SHADER: &str = r#"
struct BlurUniforms {
  tint: vec4<f32>,
  src_origin_px: vec2<f32>,
  src_size_px: vec2<f32>,
  blur_origin_px: vec2<f32>,
  blur_size_px: vec2<f32>,
  popover_origin_px: vec2<f32>,
  popover_size_px: vec2<f32>,
  direction: vec2<f32>,
  sigma: f32,
  radius_px: f32,
  reveal: f32,
  shadow_sigma_px: f32,
  shadow_alpha: f32,
  _pad2: f32,
};

struct VertexInput {
  @location(0) position: vec2<f32>,
  @location(1) screen_px: vec2<f32>,
};

struct VertexOutput {
  @builtin(position) position: vec4<f32>,
  @location(0) screen_px: vec2<f32>,
};

@group(0) @binding(0) var blur_tex: texture_2d<f32>;
@group(0) @binding(1) var blur_samp: sampler;
@group(0) @binding(2) var<uniform> u: BlurUniforms;

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
  var out: VertexOutput;
  out.position = vec4<f32>(in.position, 0.0, 1.0);
  out.screen_px = in.screen_px;
  return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
  let half = u.popover_size_px * 0.5;
  let shadow_center = u.popover_origin_px + half + vec2<f32>(0.0, u.shadow_sigma_px * 0.22);
  let p = abs(in.screen_px - shadow_center) - (half - vec2<f32>(u.radius_px));
  let dist = length(max(p, vec2<f32>(0.0))) + min(max(p.x, p.y), 0.0) - u.radius_px;
  let coverage = clamp(0.5 - dist, 0.0, 1.0) * u.reveal;
  // Continuous Gaussian shadow falloff instead of concentric stepped rects.
  let outside = max(dist, 0.0);
  let falloff = exp(-0.5 * (outside / max(u.shadow_sigma_px, 1.0)) * (outside / max(u.shadow_sigma_px, 1.0)));
  let shadow_alpha = falloff * u.shadow_alpha * (1.0 - coverage) * u.reveal;

  let uv = (in.screen_px - u.blur_origin_px) / max(u.blur_size_px, vec2<f32>(1.0));
  let blurred = textureSample(blur_tex, blur_samp, clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)));
  // macOS NSPopover vibrancy: lower backdrop saturation, lift luminance toward
  // the material, then overlay the translucent tint.
  let luma = dot(blurred.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
  let desat = mix(vec3<f32>(luma), blurred.rgb, 0.35);
  let lifted = mix(desat, vec3<f32>(1.0), u.tint.a * 0.24);
  let rgb = mix(lifted, u.tint.rgb, u.tint.a);
  // Subtle 1pt inner rim on the translucent edge.
  let rim = clamp(1.0 - abs(dist + 0.75) / 1.25, 0.0, 1.0) * coverage * u.shadow_alpha * 0.416667;
  let panel_rgb = mix(rgb, vec3<f32>(1.0), rim);
  let alpha = coverage + shadow_alpha;
  let dither = (fract(sin(dot(in.screen_px, vec2<f32>(12.9898, 78.233))) * 43758.5453) - 0.5) / 255.0;
  let out_rgb = select(vec3<f32>(0.0), (panel_rgb * coverage) / max(alpha, 1e-5), alpha > 1e-5);
  return vec4<f32>(out_rgb + vec3<f32>(dither), alpha);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BlurUniforms {
    tint: [f32; 4],
    src_origin_px: [f32; 2],
    src_size_px: [f32; 2],
    blur_origin_px: [f32; 2],
    blur_size_px: [f32; 2],
    popover_origin_px: [f32; 2],
    popover_size_px: [f32; 2],
    direction: [f32; 2],
    sigma: f32,
    radius_px: f32,
    reveal: f32,
    shadow_sigma_px: f32,
    shadow_alpha: f32,
    _pad: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BlurVertex {
    position: [f32; 2],
    screen_px: [f32; 2],
}

struct BlurPass {
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
}

struct BlurResources {
    pass_pipeline: BlurPass,
    composite_pipeline: wgpu::RenderPipeline,
    composite_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniforms_h: wgpu::Buffer,
    uniforms_v: wgpu::Buffer,
    vertices: wgpu::Buffer,
    targets: Option<([u32; 2], wgpu::Texture, wgpu::Texture, wgpu::BindGroup)>,
    composite_bg: Option<wgpu::BindGroup>,
}

impl BlurResources {
    fn new(device: &wgpu::Device, format: TextureFormat) -> Self {
        let pass_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("arc_pdf_blur_pass"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(BLUR_PASS_SHADER)),
        });
        let composite_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("arc_pdf_blur_composite"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(BLUR_COMPOSITE_SHADER)),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("arc_pdf_blur_bind_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("arc_pdf_blur_pipeline_layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let pass_pipeline = BlurPass {
            pipeline: device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("arc_pdf_blur_separable"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &pass_module,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &pass_module,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: TextureFormat::Rgba8Unorm,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            }),
            bind_group_layout: bind_group_layout.clone(),
        };
        let composite_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("arc_pdf_blur_composite"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &composite_module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<BlurVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: 0,
                            shader_location: 0,
                        },
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: std::mem::size_of::<[f32; 2]>() as u64,
                            shader_location: 1,
                        },
                    ],
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &composite_module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(alpha_blend()),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("arc_pdf_blur_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        let uniform_usage = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;
        let uniforms_h = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("arc_pdf_blur_uniforms_h"),
            size: std::mem::size_of::<BlurUniforms>() as u64,
            usage: uniform_usage,
            mapped_at_creation: false,
        });
        let uniforms_v = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("arc_pdf_blur_uniforms_v"),
            size: std::mem::size_of::<BlurUniforms>() as u64,
            usage: uniform_usage,
            mapped_at_creation: false,
        });
        let vertices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("arc_pdf_blur_vertices"),
            size: (std::mem::size_of::<BlurVertex>() * 6) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pass_pipeline,
            composite_pipeline,
            composite_layout: bind_group_layout,
            sampler,
            uniforms_h,
            uniforms_v,
            vertices,
            targets: None,
            composite_bg: None,
        }
    }
}

struct BackdropBlurCallback {
    popover: Rect,
    source_rect: Rect,
    rounding: f32,
    tint: Color32,
    reveal: f32,
    target_format: TextureFormat,
    shadow_alpha: f32,
}

impl CallbackTrait for BackdropBlurCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen_descriptor: &egui_wgpu::ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        callback_resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let ppp = screen_descriptor.pixels_per_point.max(1.0);
        let screen_px = [
            screen_descriptor.size_in_pixels[0] as f32,
            screen_descriptor.size_in_pixels[1] as f32,
        ];
        let to_px = |p: Pos2| [p.x * ppp, p.y * ppp];
        let popover_origin = to_px(self.popover.min);
        let popover_size = [self.popover.width() * ppp, self.popover.height() * ppp];
        let src_origin = to_px(self.source_rect.min);
        let src_size = [
            self.source_rect.width() * ppp,
            self.source_rect.height() * ppp,
        ];
        let sigma = 12.0 * ppp;
        let pad = (sigma * 3.5).ceil();
        let blur_origin = [
            (popover_origin[0] - pad).max(0.0),
            (popover_origin[1] - pad).max(0.0),
        ];
        let blur_max = [
            (src_origin[0] + src_size[0]).min(screen_px[0]),
            (src_origin[1] + src_size[1]).min(screen_px[1]),
        ];
        let blur_size = [
            (((popover_origin[0] + popover_size[0] + pad).min(blur_max[0]) - blur_origin[0])
                .max(4.0) / 4.0)
                .ceil()
                * 4.0,
            (((popover_origin[1] + popover_size[1] + pad).min(blur_max[1]) - blur_origin[1])
                .max(4.0) / 4.0)
                .ceil()
                * 4.0,
        ];
        let target_size = [
            (blur_size[0] * 0.25) as u32,
            (blur_size[1] * 0.25) as u32,
        ];

        let resources = callback_resources
            .entry::<PaintResources>()
            .or_insert_with(|| PaintResources::new(device, self.target_format));
        let blur = resources
            .blur
            .get_or_insert_with(|| BlurResources::new(device, self.target_format));
        let Some((source, _)) = resources.blur_source.as_ref() else {
            return Vec::new();
        };

        if blur
            .targets
            .as_ref()
            .is_none_or(|(size, ..)| *size != target_size)
        {
            let make_target = |label: &'static str| {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: target_size[0].max(1),
                        height: target_size[1].max(1),
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
            };
            let a = make_target("arc_pdf_blur_h");
            let b = make_target("arc_pdf_blur_v");
            let av = a.create_view(&wgpu::TextureViewDescriptor::default());
            let bv = b.create_view(&wgpu::TextureViewDescriptor::default());
            let bg = |view: &wgpu::TextureView,
                      uniform: &wgpu::Buffer,
                      layout: &wgpu::BindGroupLayout| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("arc_pdf_blur_bg"),
                    layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&blur.sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Buffer(
                                uniform.as_entire_buffer_binding(),
                            ),
                        },
                    ],
                })
            };
            let bg_a = bg(&av, &blur.uniforms_v, &blur.pass_pipeline.bind_group_layout);
            let composite_bg = bg(&bv, &blur.uniforms_v, &blur.composite_layout);
            blur.targets = Some((target_size, a, b, bg_a));
            blur.composite_bg = Some(composite_bg);
        }

        let [tr, tg, tb, ta] = self.tint.to_srgba_unmultiplied();
        let tint = [
            tr as f32 / 255.0,
            tg as f32 / 255.0,
            tb as f32 / 255.0,
            ta as f32 / 255.0,
        ];
        let make_uniform = |direction: [f32; 2]| BlurUniforms {
            tint,
            src_origin_px: src_origin,
            src_size_px: src_size,
            blur_origin_px: blur_origin,
            blur_size_px: blur_size,
            popover_origin_px: popover_origin,
            popover_size_px: popover_size,
            direction,
            sigma,
            radius_px: self.rounding * ppp,
            reveal: self.reveal,
            shadow_sigma_px: 6.0 * ppp,
            shadow_alpha: self.shadow_alpha,
            _pad: 0.0,
        };
        queue.write_buffer(
            &blur.uniforms_h,
            0,
            bytemuck::bytes_of(&make_uniform([1.0, 0.0])),
        );
        queue.write_buffer(
            &blur.uniforms_v,
            0,
            bytemuck::bytes_of(&make_uniform([0.0, 1.0])),
        );

        let shadow_quad = self.popover.expand(18.0);
        let corners = [
            shadow_quad.min,
            Pos2::new(shadow_quad.max.x, shadow_quad.min.y),
            shadow_quad.max,
            shadow_quad.min,
            shadow_quad.max,
            Pos2::new(shadow_quad.min.x, shadow_quad.max.y),
        ];
        let vertices: Vec<BlurVertex> = corners
            .iter()
            .map(|point| BlurVertex {
                position: to_ndc(*point, Vec2::new(screen_px[0] / ppp, screen_px[1] / ppp)),
                screen_px: to_px(*point),
            })
            .collect();
        queue.write_buffer(&blur.vertices, 0, bytemuck::cast_slice(&vertices));

        let Some((_, a, b, bg_a)) = blur.targets.as_ref() else {
            return Vec::new();
        };
        let source_view = source.create_view(&wgpu::TextureViewDescriptor::default());
        let source_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("arc_pdf_blur_source_bg"),
            layout: &blur.pass_pipeline.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&source_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&blur.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Buffer(
                        blur.uniforms_h.as_entire_buffer_binding(),
                    ),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("arc_pdf_blur_pass_h"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &a.create_view(&wgpu::TextureViewDescriptor::default()),
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&blur.pass_pipeline.pipeline);
        pass.set_bind_group(0, &source_bg, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("arc_pdf_blur_pass_v"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &b.create_view(&wgpu::TextureViewDescriptor::default()),
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&blur.pass_pipeline.pipeline);
        pass.set_bind_group(0, bg_a, &[]);
        pass.draw(0..3, 0..1);
        Vec::new()
    }

    fn paint(
        &self,
        info: PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        callback_resources: &CallbackResources,
    ) {
        render_pass.set_viewport(
            0.0,
            0.0,
            info.screen_size_px[0] as f32,
            info.screen_size_px[1] as f32,
            0.0,
            1.0,
        );
        let Some(resources) = callback_resources.get::<PaintResources>() else {
            return;
        };
        let Some(blur) = resources.blur.as_ref() else {
            return;
        };
        let Some(composite_bg) = blur.composite_bg.as_ref() else {
            return;
        };
        render_pass.set_pipeline(&blur.composite_pipeline);
        render_pass.set_bind_group(0, composite_bg, &[]);
        render_pass.set_vertex_buffer(0, blur.vertices.slice(..));
        render_pass.draw(0..6, 0..1);
    }
}

pub fn paint_backdrop_blur(
    ui: &mut egui::Ui,
    popover: Rect,
    source_rect: Rect,
    rounding: f32,
    tint: Color32,
    reveal: f32,
    target_format: TextureFormat,
    shadow_alpha: f32,
) {
    let callback = BackdropBlurCallback {
        popover,
        source_rect,
        rounding,
        tint,
        reveal,
        target_format,
        shadow_alpha,
    };
    ui.painter()
        .add(Callback::new_paint_callback(popover.expand(18.0), callback));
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
            uv: [0.0, 0.0],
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

fn push_textured_quad(out: &mut Vec<PaintVertex>, rect: Rect, screen_size_points: Vec2) {
    let corners = [
        (rect.left_top(), [0.0, 0.0]),
        (rect.right_top(), [1.0, 0.0]),
        (rect.right_bottom(), [1.0, 1.0]),
        (rect.left_bottom(), [0.0, 1.0]),
    ];
    for index in [0, 1, 2, 0, 2, 3] {
        let (point, uv) = corners[index];
        out.push(PaintVertex {
            position: to_ndc(point, screen_size_points),
            color: [1.0; 4],
            uv,
        });
    }
}

/// Triangulates a stroked polyline with shared miter/bisector joins and round
/// end caps. Independent butt-capped segment quads leave wedge-shaped gaps on
/// the outside of every bend (visible as cracks in ink annotations).
fn polyline_triangles(points: &[Pos2], width: f32) -> Vec<[Pos2; 3]> {
    let mut clean: Vec<Pos2> = Vec::with_capacity(points.len());
    for &point in points {
        if clean
            .last()
            .is_none_or(|last| (*last - point).length_sq() > f32::EPSILON)
        {
            clean.push(point);
        }
    }
    if clean.len() < 2 || width <= 0.0 {
        return Vec::new();
    }
    let radius = width * 0.5;
    let mut left = Vec::with_capacity(clean.len());
    let mut right = Vec::with_capacity(clean.len());
    let mut triangles = Vec::new();
    for index in 0..clean.len() {
        let incoming = (index > 0).then(|| unit(clean[index] - clean[index - 1]));
        let outgoing = (index + 1 < clean.len()).then(|| unit(clean[index + 1] - clean[index]));
        let offset = match (incoming, outgoing) {
            (None, Some(dir)) | (Some(dir), None) => normal(dir) * radius,
            (Some(a), Some(b)) => {
                let na = normal(a);
                let nb = normal(b);
                let mut bisector = na + nb;
                let length = bisector.length();
                if length <= 1e-4 {
                    push_fan(
                        &mut triangles,
                        clean[index],
                        radius,
                        0.0,
                        std::f32::consts::TAU,
                    );
                    nb * radius
                } else {
                    bisector /= length;
                    let denom = bisector.dot(na).max(0.25);
                    if denom < 0.5 {
                        push_fan(
                            &mut triangles,
                            clean[index],
                            radius,
                            0.0,
                            std::f32::consts::TAU,
                        );
                    }
                    bisector * (radius / denom).min(radius * 2.0)
                }
            }
            (None, None) => unreachable!(),
        };
        left.push(offset);
        right.push(-offset);
    }
    for index in 0..clean.len() - 1 {
        let a = clean[index] + left[index];
        let b = clean[index + 1] + left[index + 1];
        let c = clean[index + 1] + right[index + 1];
        let d = clean[index] + right[index];
        triangles.push([a, b, c]);
        triangles.push([a, c, d]);
    }
    let start = unit(clean[0] - clean[1]);
    let end = unit(*clean.last().unwrap() - clean[clean.len() - 2]);
    push_fan(
        &mut triangles,
        clean[0],
        radius,
        start.y.atan2(start.x) - std::f32::consts::FRAC_PI_2,
        std::f32::consts::PI,
    );
    push_fan(
        &mut triangles,
        *clean.last().unwrap(),
        radius,
        end.y.atan2(end.x) - std::f32::consts::FRAC_PI_2,
        std::f32::consts::PI,
    );
    triangles
}

fn unit(v: Vec2) -> Vec2 {
    let len = v.length();
    if len > f32::EPSILON {
        v / len
    } else {
        Vec2::ZERO
    }
}

fn normal(direction: Vec2) -> Vec2 {
    Vec2::new(-direction.y, direction.x)
}

fn push_fan(
    triangles: &mut Vec<[Pos2; 3]>,
    center: Pos2,
    radius: f32,
    start_angle: f32,
    sweep: f32,
) {
    const STEPS: usize = 10;
    for step in 0..STEPS {
        let a0 = start_angle + sweep * step as f32 / STEPS as f32;
        let a1 = start_angle + sweep * (step + 1) as f32 / STEPS as f32;
        triangles.push([
            center,
            pos2(center.x + radius * a0.cos(), center.y + radius * a0.sin()),
            pos2(center.x + radius * a1.cos(), center.y + radius * a1.sin()),
        ]);
    }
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
        let groups = batch.groups(Vec2::new(100.0, 100.0));
        let multiply: usize = groups
            .iter()
            .filter(|group| group.blend == PaintBlendMode::Multiply && group.texture.is_none())
            .map(|group| group.vertices.len())
            .sum();
        let alpha: usize = groups
            .iter()
            .filter(|group| group.blend == PaintBlendMode::Alpha && group.texture.is_none())
            .map(|group| group.vertices.len())
            .sum();
        assert_eq!(multiply, 6);
        assert!(alpha >= 12 && alpha % 3 == 0);
    }

    #[test]
    fn polyline_triangles_cover_bend_join_and_round_caps() {
        let triangles =
            polyline_triangles(&[pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(10.0, 10.0)], 4.0);
        let covers = |point: Pos2| {
            triangles.iter().any(|[a, b, c]| {
                let area = |p: Pos2, q: Pos2, r: Pos2| {
                    (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x)
                };
                let total = area(*a, *b, *c).abs();
                total > 1e-6
                    && (area(*a, *b, point).abs()
                        + area(*b, *c, point).abs()
                        + area(*c, *a, point).abs()
                        - total)
                        .abs()
                        < 1e-4
            })
        };
        // Outer corner of the bend: independent butt-capped segment quads
        // leave this region empty, producing the cracks in ink strokes.
        assert!(covers(pos2(10.5, -0.5)));
        // Round end cap beyond the final point.
        assert!(covers(pos2(10.0, 11.5)));
        assert!(covers(pos2(-1.5, 0.0)));
    }

    #[test]
    fn batch_collects_textured_commands() {
        let rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(10.0, 10.0));
        let rgba = Arc::new(vec![255, 0, 0, 255]);
        let batch = PaintBatch::new().texture(
            rect,
            42,
            rgba.clone(),
            1,
            1,
            PaintBlendMode::Multiply,
        );
        assert_eq!(batch.textures.get(&42), Some(&(rgba, 1, 1)));
        let groups = batch.groups(Vec2::new(100.0, 100.0));
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].texture, Some(42));
        assert_eq!(groups[0].blend, PaintBlendMode::Multiply);
        assert_eq!(groups[0].vertices.len(), 6);
        assert_eq!(groups[0].vertices[0].uv, [0.0, 0.0]);
        assert_eq!(groups[0].vertices[2].uv, [1.0, 1.0]);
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
