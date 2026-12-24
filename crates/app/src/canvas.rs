use arc_pdf_model::{ContentGeneration, PageId, TextSelection};
use arc_pdf_search::TextSearchHit;
use arc_pdf_worker::{ActorError, DocumentInfo, PdfiumActor, RenderGuard};
use arc_pdfium::{
    AnnotationSnapshot, AnnotationSubtype, AnnotationVectorSnapshot, Raster, Rgb, VectorGeometry,
};
use egui::{
    Color32, ColorImage, Context, Id, IdSalt, Pos2, Rect, Sense, TextureHandle, TextureOptions,
    Ui, Vec2,
};
use futures::channel::oneshot;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::paint::{paint_batch, PaintBatch, PaintBlendMode, TextureFormat};

const MAX_PAGE_TEXTURES: usize = 6;
const MAX_TILE_TEXTURES: usize = 128;
// wgpu's default max_texture_dimension_2d is 8192; leave headroom for ceil()
// rounding in the PDFium rasterizer before deciding a page fits in one texture.
const MAX_WHOLE_PAGE_PX: f32 = 8064.0;
const MAX_TEXTURE_DIM: usize = 8192;
const TILE_PX: f32 = 1024.0;
const PAGE_GAP_PT: f32 = 8.0;
const MIN_SCALE: f32 = 0.1;
const MAX_SCALE: f32 = 8.0;
const PAGE_INDICATOR_WIDTH: f32 = 80.0;
const PAGE_INDICATOR_HEIGHT: f32 = 40.0;
const PAGE_INDICATOR_INSET_X: f32 = 50.0;
const PAGE_INDICATOR_INSET_Y: f32 = 30.0;
const PAGE_INDICATOR_RADIUS: f32 = 8.0;
const PAGE_INDICATOR_HOLD: Duration = Duration::from_millis(1500);
const PAGE_INDICATOR_FADE_IN: Duration = Duration::from_millis(180);
const PAGE_INDICATOR_FADE_OUT: Duration = Duration::from_millis(220);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoomMode {
    FitWidth,
    FitPage,
    Absolute,
}

pub struct ReaderState {
    info: DocumentInfo,
    cache: PageTextureCache,
    zoom_mode: ZoomMode,
    zoom: f32,
    last_scale: f32,
    generation: u64,
    content_generation: u64,
    initialized: bool,
    target_format: TextureFormat,
    annotations: Vec<AnnotationSnapshot>,
    annotations_pending: Option<oneshot::Receiver<Result<Vec<AnnotationSnapshot>, ActorError>>>,
    vector_geometry: HashMap<(usize, usize), AnnotationVectorSnapshot>,
    geometry_pending: HashMap<
        (usize, usize),
        oneshot::Receiver<Result<Option<AnnotationVectorSnapshot>, ActorError>>,
    >,
    search_hits: Vec<TextSearchHit>,
    focused_search_hit: Option<(usize, arc_pdf_model::Rect)>,
    selection: SelectionState,
    selection_pending: Option<SelectionRequest>,
    hover_text: bool,
    hover_token: u64,
    last_hover_point: Option<(usize, i32, i32)>,
    hover_pending: Option<oneshot::Receiver<Result<Option<usize>, ActorError>>>,
    current_page: usize,
    last_scale_logged: f32,
    last_raster_scale_logged: f32,
    last_visible_log: String,
    scroll_offset: f32,
    horizontal_scroll_offset: f32,
    page_indicator: PageIndicatorState,
    page_indicator_page: usize,
    pending_go_to_page: Option<usize>,
    pending_go_to_offset: Option<f32>,
    pending_restore: Option<(usize, f32)>,
    edit_mode_active: bool,
    inspector_hint: Option<crate::inspector::InspectorPanel>,
    pending_inspector_panel: Option<crate::inspector::InspectorPanel>,
    inspector_probe: Option<oneshot::Receiver<Result<Option<usize>, ActorError>>>,
    visible_page_rects: Vec<(usize, Rect)>,
    pending_text_click: Option<(usize, arc_pdf_model::Vec2)>,
    markup_tool: crate::workmode_toolbar::MarkupTool,
    markup_color: (f32, f32, f32),
    markup_width: f32,
    markup_draft: Option<(usize, Vec<arc_pdf_model::Vec2>)>,
    fillsign_tool: Option<arc_pdf_model::FillSignTool>,
    fillsign_prompt: Option<(
        usize,
        arc_pdf_model::Vec2,
        arc_pdf_model::FillSignTool,
        String,
    )>,
    pub objects: crate::edit_objects::ObjectEditState,
    pub last_status: Option<String>,
    pub overlays: crate::overlays::OverlayState,
    pub pending_overlay_action: Option<crate::overlays::OverlayAction>,
}

struct PageIndicatorState {
    last_activity: Option<Instant>,
    alpha: f32,
    alpha_at: Instant,
}

impl Default for PageIndicatorState {
    fn default() -> Self {
        Self {
            last_activity: None,
            alpha: 0.0,
            alpha_at: Instant::now(),
        }
    }
}

impl PageIndicatorState {
    fn show(&mut self) {
        self.last_activity = Some(Instant::now());
    }

    fn opacity(&mut self, ctx: &Context) -> f32 {
        let now = Instant::now();
        let holding = self
            .last_activity
            .is_some_and(|t| now.duration_since(t) < PAGE_INDICATOR_HOLD);
        let target = if holding { 1.0 } else { 0.0 };
        if target > self.alpha {
            let step = now.duration_since(self.alpha_at).as_secs_f32()
                / PAGE_INDICATOR_FADE_IN.as_secs_f32();
            self.alpha = (self.alpha + step).min(1.0);
        } else if target < self.alpha {
            let step = now.duration_since(self.alpha_at).as_secs_f32()
                / PAGE_INDICATOR_FADE_OUT.as_secs_f32();
            self.alpha = (self.alpha - step).max(0.0);
        }
        self.alpha_at = now;
        if holding || self.alpha != target {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        let t = self.alpha.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct PagePoint {
    page: usize,
    x: f32,
    y: f32,
}

impl PagePoint {
    fn distance(self, other: Self) -> f32 {
        (self.x - other.x).hypot(self.y - other.y)
    }
}

#[derive(Clone, Debug, Default)]
struct SelectionState {
    anchor: Option<PagePoint>,
    head: Option<PagePoint>,
    selection: Option<TextSelection>,
    request_id: u64,
    releasing: bool,
    committed: bool,
    page_origin: Option<(Pos2, f32)>,
}

#[derive(Debug)]
enum SelectionRequest {
    HitPoint {
        token: u64,
        page: PageId,
        word: bool,
        rx: oneshot::Receiver<Result<Option<usize>, ActorError>>,
    },
    HitDrag {
        token: u64,
        page: PageId,
        start: Option<usize>,
        end: Option<usize>,
        start_rx: oneshot::Receiver<Result<Option<usize>, ActorError>>,
        end_rx: oneshot::Receiver<Result<Option<usize>, ActorError>>,
    },
    Range {
        token: u64,
        rx: oneshot::Receiver<Result<Option<TextSelection>, ActorError>>,
    },
}

impl ReaderState {
    pub fn new(
        info: DocumentInfo,
        actor: &PdfiumActor,
        target_format: TextureFormat,
    ) -> Self {
        let content_generation = info.generation.0;
        log::info!(
            "reader state created: pages={}, first_page_size={:?}, target_format={:?}, generation={}",
            info.page_count,
            info.page_sizes.first(),
            target_format,
            content_generation
        );
        Self {
            info,
            cache: PageTextureCache::default(),
            zoom_mode: ZoomMode::FitWidth,
            zoom: 1.0,
            last_scale: 1.0,
            generation: content_generation,
            content_generation,
            initialized: false,
            target_format,
            annotations: Vec::new(),
            annotations_pending: Some(actor.annotations()),
            vector_geometry: HashMap::new(),
            geometry_pending: HashMap::new(),
            search_hits: Vec::new(),
            focused_search_hit: None,
            selection: SelectionState::default(),
            selection_pending: None,
            hover_text: false,
            hover_token: 0,
            last_hover_point: None,
            hover_pending: None,
            current_page: 0,
            last_scale_logged: 1.0,
            last_raster_scale_logged: 2.0,
            last_visible_log: String::new(),
            scroll_offset: 0.0,
            horizontal_scroll_offset: 0.0,
            page_indicator: PageIndicatorState::default(),
            page_indicator_page: 0,
            pending_go_to_page: None,
            pending_go_to_offset: None,
            pending_restore: None,
            edit_mode_active: false,
            inspector_hint: None,
            pending_inspector_panel: None,
            inspector_probe: None,
            visible_page_rects: Vec::new(),
            pending_text_click: None,
            markup_tool: crate::workmode_toolbar::MarkupTool::Select,
            markup_color: (0.98, 0.82, 0.25),
            markup_width: 2.0,
            markup_draft: None,
            fillsign_tool: None,
            fillsign_prompt: None,
            objects: crate::edit_objects::ObjectEditState::default(),
            last_status: None,
            overlays: crate::overlays::OverlayState::default(),
            pending_overlay_action: None,
        }
    }

    pub fn place_signature(
        &mut self,
        actor: &PdfiumActor,
        page: usize,
        point: arc_pdf_model::Vec2,
        name: String,
        bytes: Vec<u8>,
    ) {
        let edit = arc_pdf_model::FillSignEdit {
            page: PageId(page as u32),
            tool: arc_pdf_model::FillSignTool::Signature,
            rect: arc_pdf_model::Rect::new(point.x, point.y, 140.0, 56.0),
            text: name,
            points: Vec::new(),
            color: (0.0, 0.0, 0.0),
            font_size: 14.0,
            image_bytes: Some(bytes),
        };
        let _ = actor.create_fill_sign(edit);
        self.annotations_pending = Some(actor.annotations());
    }

    pub fn set_fill_sign_tool(&mut self, tool: crate::workmode_toolbar::FillSignTool) {
        use crate::workmode_toolbar::FillSignTool as UiTool;
        self.fillsign_tool = match tool {
            UiTool::Selection | UiTool::Hand => None,
            UiTool::Text => Some(arc_pdf_model::FillSignTool::Text),
            UiTool::Date => Some(arc_pdf_model::FillSignTool::Date),
            UiTool::Signature => Some(arc_pdf_model::FillSignTool::Signature),
            UiTool::Check => Some(arc_pdf_model::FillSignTool::Check),
            UiTool::Cross => Some(arc_pdf_model::FillSignTool::Cross),
            UiTool::Stamp => Some(arc_pdf_model::FillSignTool::Stamp),
            UiTool::Image => Some(arc_pdf_model::FillSignTool::Image),
        };
        self.fillsign_prompt = None;
    }

    pub fn refresh_annotations(&mut self, actor: &PdfiumActor) {
        self.annotations_pending = Some(actor.annotations());
        self.vector_geometry.clear();
        self.geometry_pending.clear();
    }

    pub fn set_markup_style(
        &mut self,
        tool: crate::workmode_toolbar::MarkupTool,
        color: (f32, f32, f32),
        width: f32,
    ) {
        if self.markup_tool != tool {
            self.markup_draft = None;
            self.clear_selection();
        }
        self.markup_tool = tool;
        self.markup_color = color;
        self.markup_width = width;
    }

    pub fn current_page(&self) -> usize {
        self.current_page
    }

    pub fn go_to_page(&mut self, page: usize) {
        self.pending_go_to_page = Some(page);
        self.pending_go_to_offset = None;
        self.current_page = page.min(self.page_count().saturating_sub(1));
        self.page_indicator_page = self.current_page;
        self.page_indicator.show();
    }

    pub fn go_to_page_with_offset(&mut self, page: usize, y: f32) {
        self.pending_go_to_page = Some(page);
        self.pending_go_to_offset = Some(y);
        self.current_page = page.min(self.page_count().saturating_sub(1));
        self.page_indicator_page = self.current_page;
        self.page_indicator.show();
    }

    pub fn reading_position(&self) -> (usize, f32) {
        let scale = self.current_scale().max(f32::EPSILON);
        let mut y = self.scroll_offset;
        for (page, size) in self.info.page_sizes.iter().enumerate() {
            let height = size.height * scale;
            if y < height + PAGE_GAP_PT * 0.5 {
                return (page, (y.max(0.0) / scale).min(size.height));
            }
            y -= height + PAGE_GAP_PT;
        }
        (self.page_count().saturating_sub(1), 0.0)
    }

    pub fn restore_reading_position(&mut self, page: usize, y_offset: f32) {
        self.pending_go_to_page = None;
        self.pending_go_to_offset = None;
        self.pending_restore = Some((page, y_offset));
        self.current_page = page.min(self.page_count().saturating_sub(1));
    }

    pub fn visible_flight_sources(&self) -> Vec<(usize, TextureHandle, Rect)> {
        self.visible_page_rects
            .iter()
            .filter_map(|(page, rect)| {
                self.cache
                    .pages
                    .get(page)
                    .and_then(|entry| entry.handle.clone())
                    .map(|handle| (*page, handle, *rect))
            })
            .collect()
    }

    pub fn set_edit_mode(
        &mut self,
        active: bool,
        hint: Option<crate::inspector::InspectorPanel>,
    ) {
        self.edit_mode_active = active;
        self.inspector_hint = hint;
        if active {
            self.clear_selection();
        } else {
            self.inspector_probe = None;
        }
    }

    pub fn take_inspector_panel(&mut self) -> Option<crate::inspector::InspectorPanel> {
        self.pending_inspector_panel.take()
    }

    pub fn take_text_click(&mut self) -> Option<(usize, arc_pdf_model::Vec2)> {
        self.pending_text_click.take()
    }

    pub fn focus_search_hit(&mut self, page: usize, rect: arc_pdf_model::Rect) {
        self.focused_search_hit = Some((page, rect));
        self.go_to_page_with_offset(page, rect.origin.y);
    }

    pub fn page_count(&self) -> usize {
        self.info.page_count
    }

    pub fn selected_text(&self) -> Option<String> {
        self.selection
            .selection
            .as_ref()
            .filter(|selection| !selection.text.is_empty())
            .map(|selection| selection.text.clone())
    }

    pub fn page_size(&self, index: usize) -> Option<arc_pdf_model::Size> {
        self.info.page_sizes.get(index).copied()
    }

    pub fn set_zoom_mode(&mut self, mode: ZoomMode) {
        self.zoom_mode = mode;
    }

    pub fn zoom_in(&mut self) {
        self.set_absolute_scale((self.current_scale() * 1.25).clamp(MIN_SCALE, MAX_SCALE));
    }

    pub fn zoom_out(&mut self) {
        self.set_absolute_scale((self.current_scale() / 1.25).clamp(MIN_SCALE, MAX_SCALE));
    }

    fn current_scale(&self) -> f32 {
        if self.initialized {
            self.last_scale
        } else {
            self.zoom
        }
    }

    fn set_absolute_scale(&mut self, scale: f32) {
        self.zoom_mode = ZoomMode::Absolute;
        self.zoom = scale;
        self.invalidate_generation();
    }

    fn invalidate_generation(&mut self) {
        self.generation += 1;
        self.cache.invalidate_generation(self.generation);
    }

    pub fn apply_edit_generation(&mut self, generation: u64) {
        if generation != self.content_generation {
            self.content_generation = generation;
            self.invalidate_generation();
        }
    }

    pub fn reload_document(&mut self, info: DocumentInfo, actor: &PdfiumActor) {
        self.content_generation = info.generation.0;
        self.generation = info.generation.0;
        self.cache.invalidate_generation(self.generation);
        self.info = info;
        self.current_page = self.current_page.min(self.page_count().saturating_sub(1));
        self.annotations.clear();
        self.annotations_pending = Some(actor.annotations());
        self.vector_geometry.clear();
        self.geometry_pending.clear();
        self.search_hits.clear();
        self.focused_search_hit = None;
        self.clear_selection();
        self.hover_text = false;
        self.hover_token = 0;
        self.last_hover_point = None;
        self.hover_pending = None;
        self.pending_go_to_page = None;
        self.pending_go_to_offset = None;
        self.pending_restore = None;
        self.visible_page_rects.clear();
        self.pending_text_click = None;
        self.markup_draft = None;
        self.fillsign_prompt = None;
    }

    fn scale_for(&self, available: Vec2) -> f32 {
        let first = self.info.page_sizes.first().copied().unwrap_or(arc_pdf_model::Size::new(612.0, 792.0));
        let width = first.width.max(1.0);
        let height = first.height.max(1.0);
        let scale = match self.zoom_mode {
            ZoomMode::Absolute => self.zoom,
            ZoomMode::FitWidth => (available.x - 48.0).max(120.0) / width,
            ZoomMode::FitPage => ((available.x - 48.0).max(120.0) / width)
                .min((available.y - 48.0).max(120.0) / height),
        };
        scale.clamp(MIN_SCALE, MAX_SCALE)
    }

    fn update_scale(&mut self, scale: f32, raster_scale: f32) {
        if !self.initialized {
            self.initialized = true;
            self.last_scale = scale;
            self.last_raster_scale_logged = raster_scale;
            if self.zoom_mode != ZoomMode::Absolute {
                self.zoom = scale;
            }
            return;
        }
        if (scale - self.last_scale).abs() > 0.005
            || (raster_scale - self.last_raster_scale_logged).abs() > 0.005
        {
            self.last_scale = scale;
            self.last_raster_scale_logged = raster_scale;
            self.invalidate_generation();
        }
    }

    pub fn copy_selection(&self, ctx: &Context) -> bool {
        let Some(text) = self
            .selection
            .selection
            .as_ref()
            .map(|selection| selection.text.as_str())
            .filter(|text| !text.is_empty())
        else {
            return false;
        };
        ctx.output_mut(|output| {
            output
                .commands
                .push(egui::OutputCommand::CopyText(text.to_owned()))
        });
        true
    }

    fn next_selection_token(&mut self) -> u64 {
        self.selection.request_id = self.selection.request_id.wrapping_add(1);
        self.selection_pending = None;
        self.selection.request_id
    }

    pub fn clear_selection(&mut self) {
        let request_id = self.next_selection_token();
        self.selection = SelectionState {
            request_id,
            ..Default::default()
        };
        self.overlays.dismiss_markup();
        crate::logger::selection_log(format_args!("clear token={request_id}"));
    }

    fn begin_selection(
        &mut self,
        actor: &PdfiumActor,
        at: PagePoint,
        word: bool,
        page_origin: Pos2,
        scale: f32,
    ) {
        let token = self.next_selection_token();
        crate::logger::selection_log(format_args!(
            "begin anchor=({:.2},{:.2})@page{} page_origin=({:.2},{:.2}) scale={:.4} word={} token={}",
            at.x, at.y, at.page, page_origin.x, page_origin.y, scale, word, token
        ));
        self.selection = SelectionState {
            anchor: Some(at),
            head: Some(at),
            request_id: token,
            page_origin: Some((page_origin, scale)),
            ..Default::default()
        };
        self.overlays.dismiss_markup();
        self.request_selection_hit(actor, at, word, token);
    }

    fn request_selection_hit(
        &mut self,
        actor: &PdfiumActor,
        at: PagePoint,
        word: bool,
        token: u64,
    ) {
        let page = PageId(at.page as u32);
        let rx = actor.hit_test_text(page, arc_pdf_model::Vec2::new(at.x, at.y));
        crate::logger::selection_log(format_args!(
            "hit_point page={} point=({:.2},{:.2}) word={} token={}",
            at.page, at.x, at.y, word, token
        ));
        self.selection_pending = Some(SelectionRequest::HitPoint { token, page, word, rx });
    }

    fn request_drag_selection(&mut self, actor: &PdfiumActor, anchor: PagePoint, head: PagePoint) {
        let token = self.next_selection_token();
        crate::logger::selection_log(format_args!(
            "hit_drag anchor=({:.2},{:.2})@p{} head=({:.2},{:.2})@p{} token={}",
            anchor.x, anchor.y, anchor.page, head.x, head.y, head.page, token
        ));
        let anchor_page = PageId(anchor.page as u32);
        let head_page = PageId(head.page as u32);
        let start_rx = actor.hit_test_text(anchor_page, arc_pdf_model::Vec2::new(anchor.x, anchor.y));
        let end_rx = actor.hit_test_text(head_page, arc_pdf_model::Vec2::new(head.x, head.y));
        self.selection_pending = Some(SelectionRequest::HitDrag {
            token,
            page: head_page,
            start: None,
            end: None,
            start_rx,
            end_rx,
        });
    }

    fn finish_selection(&mut self, actor: &PdfiumActor, ctx: &Context) {
        self.selection.anchor = None;
        self.selection.head = None;
        crate::logger::selection_log(format_args!(
            "finish pending={} releasing_will_wait={}",
            self.selection_pending.is_some(),
            self.selection.releasing
        ));
        if self.selection_pending.is_some() {
            self.selection.releasing = true;
            ctx.request_repaint_after(Duration::from_millis(16));
        } else {
            self.commit_selection(actor, ctx);
        }
    }

    fn commit_selection(&mut self, actor: &PdfiumActor, ctx: &Context) {
        if self.selection.committed {
            return;
        }
        self.selection.committed = true;
        self.selection.releasing = false;
        crate::logger::selection_log(format_args!(
            "commit subtype={:?} selection={:?}",
            self.markup_subtype(),
            self.selection.selection.as_ref().map(|s| (
                s.page.0,
                s.start,
                s.count,
                s.text.as_str(),
                s.rects.clone()
            ))
        ));
        let Some(selection) = self
            .selection
            .selection
            .clone()
            .filter(|selection| !selection.is_empty())
        else {
            self.overlays.dismiss_markup();
            ctx.request_repaint();
            return;
        };
        // Swift `showSelectionPanelIfNeeded` / GPUI `SelectionCommitted`:
        // a markup tool creates the annotation directly; otherwise show the
        // anchored markup panel only after mouse-up commits the gesture.
        if let Some(subtype) = self.markup_subtype() {
            let edit = arc_pdf_worker::MarkupEdit {
                page: selection.page,
                style: arc_pdf_model::MarkupStyle {
                    subtype,
                    color: self.markup_color,
                },
                quads: selection.rects,
            };
            let _ = actor.create_markup(edit);
            self.annotations_pending = Some(actor.annotations());
            self.clear_selection();
        } else if !selection.rects.is_empty() {
            let (origin, scale) = self
                .selection
                .page_origin
                .unwrap_or_else(|| (Pos2::ZERO, self.current_scale()));
            let screen_rects: Vec<Rect> = selection
                .rects
                .iter()
                .map(|rect| page_view_rect(*rect, Rect::from_min_size(origin, Vec2::ZERO), scale))
                .collect();
            let bounds = screen_rects
                .iter()
                .copied()
                .reduce(|a, b| a.union(b))
                .unwrap_or_else(|| Rect::from_min_size(origin, Vec2::ZERO));
            crate::logger::selection_log(format_args!(
                "panel page={} page_origin=({:.2},{:.2}) scale={:.4} bounds={:?} quads={}",
                selection.page.0, origin.x, origin.y, scale, bounds, selection.rects.len()
            ));
            self.overlays.open_markup(
                bounds,
                selection.page.0 as usize,
                selection.rects.clone(),
                selection.text.clone(),
            );
        }
        ctx.request_repaint();
    }

    fn apply_selection(&mut self, actor: &PdfiumActor, ctx: &Context, selection: TextSelection, token: u64) {
        if token != self.selection.request_id || self.selection.committed {
            crate::logger::selection_log(format_args!(
                "apply_dropped token={} request_id={} committed={} page={} start={} count={}",
                token,
                self.selection.request_id,
                self.selection.committed,
                selection.page.0,
                selection.start,
                selection.count
            ));
            return;
        }
        crate::logger::selection_log(format_args!(
            "apply token={} page={} start={} count={} text={:?} rects={:?}",
            token,
            selection.page.0,
            selection.start,
            selection.count,
            selection.text,
            selection.rects
        ));
        self.selection.selection = Some(selection);
        if self.selection.releasing {
            self.commit_selection(actor, ctx);
        } else {
            ctx.request_repaint();
        }
    }

    fn poll_selection(&mut self, actor: &PdfiumActor, ctx: &Context) {
        let Some(request) = self.selection_pending.take() else {
            return;
        };
        match request {
            SelectionRequest::HitPoint {
                token,
                page,
                word,
                mut rx,
            } => match rx.try_recv() {
                Ok(Some(Ok(Some(index)))) if token == self.selection.request_id => {
                    crate::logger::selection_log(format_args!(
                        "hit_point_result index={} word={} token={}",
                        index, word, token
                    ));
                    let range_rx = actor.select_text(page, index, index, token, word);
                    self.selection_pending = Some(SelectionRequest::Range { token, rx: range_rx });
                    ctx.request_repaint_after(Duration::from_millis(16));
                }
                Ok(None) => {
                    self.selection_pending =
                        Some(SelectionRequest::HitPoint { token, page, word, rx });
                    ctx.request_repaint_after(Duration::from_millis(16));
                }
                Ok(Some(Err(error))) => log::debug!("selection hit test failed: {error}"),
                _ => {}
            },
            SelectionRequest::HitDrag {
                token,
                page,
                mut start,
                mut end,
                mut start_rx,
                mut end_rx,
            } => {
                if start.is_none() {
                    match start_rx.try_recv() {
                        Ok(Some(Ok(index))) => start = index,
                        Ok(Some(Err(error))) => {
                            log::debug!("selection start hit test failed: {error}");
                            start = Some(usize::MAX);
                        }
                        Ok(None) => {}
                        Err(_) => start = Some(usize::MAX),
                    }
                }
                if end.is_none() {
                    match end_rx.try_recv() {
                        Ok(Some(Ok(index))) => end = index,
                        Ok(Some(Err(error))) => {
                            log::debug!("selection end hit test failed: {error}");
                            end = Some(usize::MAX);
                        }
                        Ok(None) => {}
                        Err(_) => end = Some(usize::MAX),
                    }
                }
                if let (Some(start), Some(end)) = (start, end) {
                    if token == self.selection.request_id
                        && start != usize::MAX
                        && end != usize::MAX
                        && start != end
                    {
                        crate::logger::selection_log(format_args!(
                            "hit_drag_result start={} end={} token={}",
                            start, end, token
                        ));
                        let range_rx =
                            actor.select_text(page, start.min(end), start.max(end), token, false);
                        self.selection_pending = Some(SelectionRequest::Range { token, rx: range_rx });
                        ctx.request_repaint_after(Duration::from_millis(16));
                    }
                } else if start != Some(usize::MAX) && end != Some(usize::MAX) {
                    self.selection_pending = Some(SelectionRequest::HitDrag {
                        token,
                        page,
                        start,
                        end,
                        start_rx,
                        end_rx,
                    });
                    ctx.request_repaint_after(Duration::from_millis(16));
                }
            }
            SelectionRequest::Range { token, mut rx } => match rx.try_recv() {
                Ok(Some(Ok(Some(selection)))) => self.apply_selection(actor, ctx, selection, token),
                Ok(None) => {
                    self.selection_pending = Some(SelectionRequest::Range { token, rx });
                    ctx.request_repaint_after(Duration::from_millis(16));
                }
                Ok(Some(Ok(None))) => {}
                Ok(Some(Err(error))) => log::debug!("text selection failed: {error}"),
                Err(_) => {}
            },
        }
    }

    fn poll_hover_cursor(&mut self, ctx: &Context) {
        if let Some(mut rx) = self.hover_pending.take() {
            match rx.try_recv() {
                Ok(Some(Ok(hit))) => {
                    let hit = hit.is_some();
                    if self.hover_text != hit {
                        self.hover_text = hit;
                        ctx.request_repaint();
                    }
                }
                Ok(None) => {
                    self.hover_pending = Some(rx);
                    ctx.request_repaint_after(Duration::from_millis(16));
                }
                Ok(Some(Err(error))) => log::debug!("hover text hit test failed: {error}"),
                Err(_) => {}
            }
        }
    }

    fn update_hover_cursor(&mut self, actor: &PdfiumActor, page: usize, point: arc_pdf_model::Vec2) {
        let cell = (
            page,
            (point.x / 4.0).floor() as i32,
            (point.y / 4.0).floor() as i32,
        );
        if self.last_hover_point == Some(cell) {
            return;
        }
        self.last_hover_point = Some(cell);
        self.hover_token = self.hover_token.wrapping_add(1);
        self.hover_pending = Some(actor.hit_test_text(
            PageId(page as u32),
            point,
        ));
    }

    fn poll_annotations(&mut self, actor: &PdfiumActor, ctx: &Context) {
        if let Some(mut receiver) = self.annotations_pending.take() {
            match receiver.try_recv() {
                Ok(Some(Ok(annotations))) => {
                    self.annotations = annotations;
                    ctx.request_repaint();
                }
                Ok(Some(Err(error))) => {
                    log::debug!("annotation list unavailable: {error}");
                }
                Ok(None) => self.annotations_pending = Some(receiver),
                Err(_) => {}
            }
        }
        let ink_keys: Vec<(usize, usize)> = self
            .annotations
            .iter()
            .filter(|annotation| annotation.subtype == AnnotationSubtype::Ink)
            .map(|annotation| (annotation.page.0 as usize, annotation.index))
            .collect();
        for key in ink_keys {
            if self.vector_geometry.contains_key(&key) || self.geometry_pending.contains_key(&key) {
                continue;
            }
            let receiver = actor.annotation_geometry(PageId(key.0 as u32), key.1);
            self.geometry_pending.insert(key, receiver);
        }
        let mut completed = Vec::new();
        for (key, receiver) in &mut self.geometry_pending {
            match receiver.try_recv() {
                Ok(Some(Ok(Some(geometry)))) => {
                    self.vector_geometry.insert(*key, geometry);
                    completed.push(*key);
                }
                Ok(Some(Ok(None))) => completed.push(*key),
                Ok(Some(Err(error))) => {
                    log::debug!("annotation geometry {key:?} failed: {error}");
                    completed.push(*key);
                }
                Ok(None) => {}
                Err(_) => completed.push(*key),
            }
        }
        for key in completed {
            self.geometry_pending.remove(&key);
        }
    }

    fn markup_subtype(&self) -> Option<arc_pdf_model::MarkupSubtype> {
        use crate::workmode_toolbar::MarkupTool;
        match self.markup_tool {
            MarkupTool::Highlight => Some(arc_pdf_model::MarkupSubtype::Highlight),
            MarkupTool::Strikeout => Some(arc_pdf_model::MarkupSubtype::Strikeout),
            MarkupTool::Underline => Some(arc_pdf_model::MarkupSubtype::Underline),
            MarkupTool::Squiggly => Some(arc_pdf_model::MarkupSubtype::Squiggly),
            _ => None,
        }
    }

    fn is_draw_markup(&self) -> bool {
        use crate::workmode_toolbar::MarkupTool;
        matches!(
            self.markup_tool,
            MarkupTool::Pen
                | MarkupTool::Highlighter
                | MarkupTool::Rectangle
                | MarkupTool::Circle
                | MarkupTool::Line
                | MarkupTool::Arrow
        )
    }

    fn commit_annotation(&mut self, actor: &PdfiumActor, edit: arc_pdf_model::AnnotationEdit) {
        let _ = actor.create_annotation(edit);
        self.annotations_pending = Some(actor.annotations());
    }

    fn finish_markup_draft(&mut self, actor: &PdfiumActor, page: usize) {
        use crate::workmode_toolbar::MarkupTool;
        let Some((draft_page, points)) = self.markup_draft.take() else {
            return;
        };
        if draft_page != page || points.len() < 2 {
            return;
        }
        let (kind, opacity, width) = match self.markup_tool {
            MarkupTool::Highlighter => (arc_pdf_model::AnnotationKind::Highlighter, 0.5, 20.0),
            MarkupTool::Pen => (arc_pdf_model::AnnotationKind::Ink, 1.0, self.markup_width),
            MarkupTool::Rectangle => (arc_pdf_model::AnnotationKind::Rectangle, 1.0, self.markup_width),
            MarkupTool::Circle => (arc_pdf_model::AnnotationKind::Circle, 1.0, self.markup_width),
            MarkupTool::Line => (arc_pdf_model::AnnotationKind::Line, 1.0, self.markup_width),
            MarkupTool::Arrow => (arc_pdf_model::AnnotationKind::Arrow, 1.0, self.markup_width),
            _ => return,
        };
        let first = points[0];
        let mut min_x = first.x;
        let mut min_y = first.y;
        let mut max_x = first.x;
        let mut max_y = first.y;
        for point in &points[1..] {
            min_x = min_x.min(point.x);
            min_y = min_y.min(point.y);
            max_x = max_x.max(point.x);
            max_y = max_y.max(point.y);
        }
        let edit = arc_pdf_model::AnnotationEdit {
            page: PageId(page as u32),
            kind,
            rect: arc_pdf_model::Rect::new(min_x, min_y, max_x - min_x, max_y - min_y),
            points,
            color: self.markup_color,
            opacity,
            line_width: width,
            contents: String::new(),
        };
        self.commit_annotation(actor, edit);
    }

    fn commit_point_annotation(&mut self, actor: &PdfiumActor, page: usize, point: arc_pdf_model::Vec2) {
        use crate::workmode_toolbar::MarkupTool;
        let (kind, color, contents) = match self.markup_tool {
            MarkupTool::Note => (
                arc_pdf_model::AnnotationKind::TextNote,
                (1.0, 0.84, 0.0),
                "Note".to_owned(),
            ),
            MarkupTool::Emoji => (
                arc_pdf_model::AnnotationKind::Stamp,
                self.markup_color,
                "⭐".to_owned(),
            ),
            _ => return,
        };
        let edit = arc_pdf_model::AnnotationEdit {
            page: PageId(page as u32),
            kind,
            rect: arc_pdf_model::Rect::new(point.x - 10.0, point.y - 10.0, 20.0, 20.0),
            points: Vec::new(),
            color,
            opacity: 1.0,
            line_width: 1.0,
            contents,
        };
        self.commit_annotation(actor, edit);
    }

    fn erase_annotation_at(&mut self, actor: &PdfiumActor, page: usize, rect: Rect, scale: f32, pos: Pos2) {
        let point = screen_to_page_point(pos, rect, scale);
        let target = self.annotations.iter().find(|annotation| {
            if annotation.page.0 as usize != page {
                return false;
            }
            let bounds = annotation.rect;
            point.x >= bounds.origin.x
                && point.x <= bounds.origin.x + bounds.size.width
                && point.y >= bounds.origin.y
                && point.y <= bounds.origin.y + bounds.size.height
        });
        let Some(target) = target.cloned() else {
            return;
        };
        let _ = actor.remove_annotation(PageId(page as u32), target.index);
        self.annotations_pending = Some(actor.annotations());
    }

    fn paint_markup_draft(
        &self,
        ui: &mut Ui,
        page: usize,
        rect: Rect,
        page_size: Vec2,
        scale: f32,
    ) {
        let Some((draft_page, points)) = self.markup_draft.as_ref() else {
            return;
        };
        if *draft_page != page || points.len() < 2 {
            return;
        }
        let color = Color32::from_rgb(
            (self.markup_color.0 * 255.0) as u8,
            (self.markup_color.1 * 255.0) as u8,
            (self.markup_color.2 * 255.0) as u8,
        );
        let screen_points: Vec<Pos2> = points
            .iter()
            .map(|point| page_to_view(*point, rect, page_size, scale))
            .collect();
        let width = if self.markup_tool == crate::workmode_toolbar::MarkupTool::Highlighter {
            20.0 * scale
        } else {
            (self.markup_width * scale).max(1.0)
        };
        ui.painter().add(egui::Shape::line(
            screen_points,
            egui::Stroke::new(width, color),
        ));
    }

    fn begin_fillsign(
        &mut self,
        actor: &PdfiumActor,
        page: usize,
        point: arc_pdf_model::Vec2,
    ) {
        use arc_pdf_model::FillSignTool;
        let Some(tool) = self.fillsign_tool else {
            return;
        };
        match tool {
            FillSignTool::Text | FillSignTool::Date => {
                self.fillsign_prompt = Some((page, point, tool, String::new()));
            }
            FillSignTool::Image => {
                let Some(path) = rfd::FileDialog::new()
                    .add_filter("Image", &["png", "jpg", "jpeg"])
                    .pick_file()
                else {
                    return;
                };
                let Ok(bytes) = std::fs::read(path) else {
                    return;
                };
                self.commit_fillsign(actor, page, point, tool, String::new(), Some(bytes));
            }
            FillSignTool::Signature => {
                self.commit_fillsign(actor, page, point, tool, "Signature".to_owned(), None);
            }
            FillSignTool::Check => {
                self.commit_fillsign(actor, page, point, tool, "✓".to_owned(), None);
            }
            FillSignTool::Cross => {
                self.commit_fillsign(actor, page, point, tool, "✕".to_owned(), None);
            }
            FillSignTool::Stamp => {
                self.commit_fillsign(actor, page, point, tool, "APPROVED".to_owned(), None);
            }
        }
    }

    fn commit_fillsign(
        &mut self,
        actor: &PdfiumActor,
        page: usize,
        point: arc_pdf_model::Vec2,
        tool: arc_pdf_model::FillSignTool,
        text: String,
        image_bytes: Option<Vec<u8>>,
    ) {
        let size = match tool {
            arc_pdf_model::FillSignTool::Text => (180.0, 28.0),
            arc_pdf_model::FillSignTool::Date => (120.0, 28.0),
            arc_pdf_model::FillSignTool::Signature => (180.0, 56.0),
            arc_pdf_model::FillSignTool::Check
            | arc_pdf_model::FillSignTool::Cross
            | arc_pdf_model::FillSignTool::Stamp => (32.0, 32.0),
            arc_pdf_model::FillSignTool::Image => (140.0, 140.0),
        };
        let edit = arc_pdf_model::FillSignEdit {
            page: PageId(page as u32),
            tool,
            rect: arc_pdf_model::Rect::new(point.x, point.y, size.0, size.1),
            text,
            points: Vec::new(),
            color: (0.0, 0.0, 0.0),
            font_size: 14.0,
            image_bytes,
        };
        let _ = actor.create_fill_sign(edit);
        self.annotations_pending = Some(actor.annotations());
    }

    fn draw_fillsign_prompt(&mut self, ctx: &Context, actor: &PdfiumActor) {
        let Some((page, point, tool, mut text)) = self.fillsign_prompt.take() else {
            return;
        };
        let title = match tool {
            arc_pdf_model::FillSignTool::Text => "Fill Text",
            arc_pdf_model::FillSignTool::Date => "Fill Date",
            _ => "Fill & Sign",
        };
        let mut done = false;
        let mut cancelled = false;
        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .default_width(260.0)
            .show(ctx, |ui| {
                ui.label(match tool {
                    arc_pdf_model::FillSignTool::Date => "Date text",
                    _ => "Content",
                });
                let response = ui.text_edit_singleline(&mut text);
                if response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                    done = true;
                }
                ui.horizontal(|ui| {
                    if ui.button("OK").clicked() {
                        done = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancelled = true;
                    }
                });
                response.request_focus();
            });
        if done {
            self.commit_fillsign(actor, page, point, tool, text, None);
        } else if !cancelled {
            self.fillsign_prompt = Some((page, point, tool, text));
        }
    }

    fn draw_form_editor(&mut self, ctx: &Context, actor: &PdfiumActor) {
        let Some((_, _, mut value)) = self.objects.form_field().cloned() else {
            return;
        };
        let mut done = false;
        let mut cancelled = false;
        egui::Window::new("Form Field")
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                if ui.text_edit_multiline(&mut value).lost_focus()
                    && ui.input(|input| input.key_pressed(egui::Key::Enter))
                {
                    done = true;
                }
                ui.horizontal(|ui| {
                    if ui.button("OK").clicked() {
                        done = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancelled = true;
                    }
                });
            });
        if done {
            self.objects.update_form_editor(value);
            self.objects.commit_form_editor(actor);
            self.objects.request_snapshot(actor);
        } else if cancelled {
            self.objects.cancel_form_editor();
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, actor: &PdfiumActor, document_path: &std::path::Path) {
        let ctx = ui.ctx().clone();
        self.poll_annotations(actor, &ctx);
        self.poll_selection(actor, &ctx);
        self.poll_hover_cursor(&ctx);
        self.overlays.poll(&ctx, actor);
        if let Some(crate::edit_objects::ObjectStatus::Image(raster)) =
            self.objects.poll(&ctx, actor)
        {
            self.cache.store_extracted_image(&ctx, &raster);
        }
        if let Some(status) = self.objects.take_status() {
            // surfaced through the status bar by the host app
            self.last_status = Some(status);
        }
        if let Some(panel) = self.objects.pending_inspector.take() {
            self.pending_inspector_panel = Some(panel);
        }
        if let Some(mut rx) = self.inspector_probe.take() {
            match rx.try_recv() {
                Ok(Some(Ok(Some(_)))) => {
                    self.pending_inspector_panel =
                        Some(crate::inspector::InspectorPanel::Text);
                    ctx.request_repaint();
                }
                Ok(Some(Ok(None))) => {}
                Ok(Some(Err(error))) => log::debug!("edit hit test failed: {error}"),
                Ok(None) => self.inspector_probe = Some(rx),
                Err(_) => {}
            }
        }
        let viewport = ui.available_rect_before_wrap();
        let zoom_delta = ui.input(|input| input.zoom_delta());
        let hover_pos = ui.input(|input| input.pointer.hover_pos());
        let mut scroll_override = None;
        let mut horizontal_scroll_override = None;
        // Pinch gestures and ctrl/cmd + wheel arrive as a zoom delta; keep the
        // document point under the pointer fixed while the page rescales.
        if (zoom_delta - 1.0).abs() > 1e-3 && hover_pos.is_none_or(|pos| viewport.contains(pos)) {
            let old_scale = self.current_scale().max(f32::EPSILON);
            let factor = zoom_delta.clamp(0.8, 1.25);
            let new_scale = (old_scale * factor).clamp(MIN_SCALE, MAX_SCALE);
            if (new_scale - old_scale).abs() > 1e-4 {
                self.set_absolute_scale(new_scale);
                // Zoom out anchors at the viewport centre so the page shrinks
                // in place instead of drifting off screen.
                let anchor_y = if factor < 1.0 {
                    viewport.height() * 0.5
                } else {
                    hover_pos.map_or(viewport.height() * 0.5, |pos| pos.y - viewport.top())
                };
                let anchor_x = if factor < 1.0 {
                    viewport.width() * 0.5
                } else {
                    hover_pos.map_or(viewport.width() * 0.5, |pos| pos.x - viewport.left())
                };
                let ratio = new_scale / old_scale;
                scroll_override =
                    Some(((self.scroll_offset + anchor_y) * ratio - anchor_y).max(0.0));
                // Pages narrower than the viewport are centred by
                // ((row_width - page_width) * 0.5).max(0.0); include the change
                // of that padding so the anchor point does not drift as the page
                // grows past the viewport width.
                let page_width_pt = self
                    .info
                    .page_sizes
                    .get(self.current_page)
                    .map(|size| size.width)
                    .unwrap_or(612.0);
                let centre_pad = |s: f32| ((viewport.width() - page_width_pt * s) * 0.5).max(0.0);
                let pad_old = centre_pad(old_scale);
                let pad_new = centre_pad(new_scale);
                horizontal_scroll_override = Some(
                    ((self.horizontal_scroll_offset + anchor_x - pad_old) * ratio - anchor_x
                        + pad_new)
                        .max(0.0),
                );
            }
        }
        let available = viewport.size();
        let scale = self.scale_for(available);
        let pixels_per_point = ui.ctx().pixels_per_point();
        // pdfcraft: page rasters are rendered at device scale, so one raster
        // texel maps to one physical screen pixel instead of one egui point.
        let raster_scale = scale * pixels_per_point;
        self.update_scale(scale, raster_scale);
        if (scale - self.last_scale_logged).abs() > 0.005
            || (raster_scale - self.last_raster_scale_logged).abs() > 0.005
        {
            log::info!(
                "reader layout: available={:?} layout_scale={:.3} raster_scale={:.3} ppp={:.2} mode={:?} generation={}",
                available,
                scale,
                raster_scale,
                pixels_per_point,
                self.zoom_mode,
                self.generation
            );
            crate::logger::selection_log(format_args!(
                "reader_layout viewport={:?} available={:?} scale={:.4} raster_scale={:.4} ppp={:.2}",
                viewport, available, scale, raster_scale, pixels_per_point
            ));
            self.last_scale_logged = scale;
            self.last_raster_scale_logged = raster_scale;
        }

        let press_frame = ui.input(|input| input.pointer.primary_pressed());
        let release_frame = ui.input(|input| input.pointer.primary_released());
        let pointer_down = ui.input(|input| input.pointer.primary_down());
        let press_origin = ui.input(|input| input.pointer.press_origin());
        let press_on_page = press_origin
            .is_some_and(|pos| self.visible_page_rects.iter().any(|(_, rect)| rect.contains(pos)));
        if press_frame && !press_on_page {
            self.clear_selection();
        }
        self.visible_page_rects.clear();
        let mut visible = HashSet::new();
        let mut first_visible = self.page_count();
        let go_to_page = self.pending_go_to_page.take();
        let go_to_offset = self.pending_go_to_offset.take();
        if let Some((page, y_offset)) = self.pending_restore.take() {
            let mut target = 0.0;
            for index in 0..page.min(self.page_count()) {
                let size = self
                    .info
                    .page_sizes
                    .get(index)
                    .copied()
                    .unwrap_or(arc_pdf_model::Size::new(612.0, 792.0));
                target += size.height * scale + PAGE_GAP_PT;
            }
            scroll_override = Some(target + y_offset * scale);
        }
        let mut area = crate::scrollbar::ArcScrollArea::both()
            .id_salt("pdf_reader_pages")
            .auto_shrink([false, false]);
        if let Some(offset) = scroll_override {
            area = area.vertical_scroll_offset(offset);
        }
        if let Some(offset) = horizontal_scroll_override {
            area = area.horizontal_scroll_offset(offset);
        }
        let scroll_output = area.show_output(ui, |ui| {
            let row_width = ui.available_width();
            for page in 0..self.page_count() {
                let size = self
                    .info
                    .page_sizes
                    .get(page)
                    .copied()
                    .unwrap_or(arc_pdf_model::Size::new(612.0, 792.0));
                let page_size = Vec2::new(size.width * scale, size.height * scale);
                // Keep the page's centre aligned with the visible column when it
                // is narrower than the viewport (zoomed below fit-width).
                let top_left = ui.cursor().min
                    + Vec2::new(((row_width - page_size.x) * 0.5).max(0.0), 0.0);
                let rect = Rect::from_min_size(top_left, page_size);
                let response = ui.allocate_rect(rect, Sense::click_and_drag());
                if response.secondary_clicked() {
                    if let Some(pos) = response.interact_pointer_pos() {
                        self.overlays.open_context(
                            pos,
                            self.selected_text().unwrap_or_default(),
                            document_path.to_path_buf(),
                        );
                    }
                }
                let selection_gesture = !self.edit_mode_active
                    && !self.is_draw_markup()
                    && self.markup_tool != crate::workmode_toolbar::MarkupTool::Hand;
                if selection_gesture {
                    // egui clears `press_origin` on release, so the anchor must
                    // be captured while the button is still down.
                    if press_frame {
                        if let Some(press) = press_origin.filter(|pos| rect.contains(*pos)) {
                            let point = screen_to_page_point(press, rect, scale);
                            self.begin_selection(
                                actor,
                                PagePoint {
                                    page,
                                    x: point.x,
                                    y: point.y,
                                },
                                false,
                                rect.min,
                                scale,
                            );
                        }
                    }
                    if pointer_down {
                        if let Some(anchor) = self.selection.anchor {
                            if let Some(pos) = ui
                                .input(|input| input.pointer.hover_pos().or(input.pointer.latest_pos()))
                                .filter(|pos| rect.contains(*pos))
                            {
                                let point = screen_to_page_point(pos, rect, scale);
                                let head = PagePoint {
                                    page,
                                    x: point.x,
                                    y: point.y,
                                };
                                if self
                                    .selection
                                    .head
                                    .is_none_or(|last| last.distance(head) >= 5.0)
                                {
                                    self.selection.head = Some(head);
                                    self.request_drag_selection(actor, anchor, head);
                                }
                            }
                        }
                    }
                    if response.double_clicked() {
                        if let Some(pos) = response.interact_pointer_pos() {
                            let point = screen_to_page_point(pos, rect, scale);
                            self.begin_selection(
                                actor,
                                PagePoint {
                                    page,
                                    x: point.x,
                                    y: point.y,
                                },
                                true,
                                rect.min,
                                scale,
                            );
                            self.finish_selection(actor, &ctx);
                        }
                    }
                    if release_frame && self.selection.anchor.is_some() {
                        self.finish_selection(actor, &ctx);
                    }
                    if response.hovered() {
                        if let Some(pos) = response.interact_pointer_pos() {
                            let point = screen_to_page_point(pos, rect, scale);
                            self.update_hover_cursor(actor, page, point);
                        }
                        if self.hover_text {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                        }
                    }
                }
                if self.edit_mode_active {
                    self.objects.request_page(actor, page);
                }
                if !self.edit_mode_active {
                    if response.drag_started() && self.markup_draft.is_none() && self.is_draw_markup() {
                        let press = ui.input(|input| input.pointer.press_origin());
                        if let Some(press) = press.filter(|pos| rect.contains(*pos)) {
                            let point = screen_to_page_point(press, rect, scale);
                            self.markup_draft = Some((page, vec![point]));
                        }
                    }
                    if let Some((draft_page, points)) = self.markup_draft.as_mut() {
                        if *draft_page == page && response.dragged() {
                            if let Some(pos) = response.interact_pointer_pos() {
                                let point = screen_to_page_point(pos, rect, scale);
                                if points.last().is_none_or(|last| {
                                    (last.x - point.x).hypot(last.y - point.y) > 1.0
                                }) {
                                    points.push(point);
                                }
                            }
                        }
                    }
                    if response.drag_stopped() && self.is_draw_markup() {
                        self.finish_markup_draft(actor, page);
                    }
                }
                if response.clicked() && !self.edit_mode_active {
                    if let Some(pos) = response.interact_pointer_pos() {
                        let point = screen_to_page_point(pos, rect, scale);
                        self.objects.form_field_at(actor, page, point);
                        if self.fillsign_tool.is_some() {
                            self.begin_fillsign(actor, page, point);
                        } else {
                            match self.markup_tool {
                                crate::workmode_toolbar::MarkupTool::Note
                                | crate::workmode_toolbar::MarkupTool::Emoji => {
                                    self.commit_point_annotation(actor, page, point);
                                }
                                crate::workmode_toolbar::MarkupTool::Eraser => {
                                    self.erase_annotation_at(actor, page, rect, scale, pos);
                                }
                                _ => {}
                            }
                        }
                    }
                }
                if response.clicked() && self.edit_mode_active {
                    if let Some(pos) = response.interact_pointer_pos() {
                        let point = screen_to_page_point(pos, rect, scale);
                        if self.objects.select(actor, page, point) {
                            // Inspector panel is queued by the object state.
                        } else if self.inspector_hint
                            == Some(crate::inspector::InspectorPanel::Text)
                        {
                            if let Some((index, model)) = self.objects.create_text(actor, page, point) {
                                self.pending_text_click = Some((page, point));
                                let _ = (index, model);
                            }
                        } else {
                            match self.inspector_hint {
                                Some(crate::inspector::InspectorPanel::Text) => {
                                    self.pending_inspector_panel =
                                        Some(crate::inspector::InspectorPanel::Text);
                                    self.pending_text_click = Some((page, point));
                                }
                                Some(panel) => self.pending_inspector_panel = Some(panel),
                                None => {
                                    self.inspector_probe =
                                        Some(actor.hit_test_text(PageId(page as u32), point));
                                    self.pending_text_click = Some((page, point));
                                }
                            }
                        }
                    }
                }
                if self.edit_mode_active {
                    if response.drag_started() {
                        if let Some(pos) = response.interact_pointer_pos() {
                            self.objects.begin_drag(page, screen_to_page_point(pos, rect, scale));
                        }
                    }
                    if response.dragged() {
                        if let Some(pos) = response.interact_pointer_pos() {
                            self.objects.update_drag(screen_to_page_point(pos, rect, scale));
                        }
                    }
                    if response.drag_stopped() {
                        self.objects.commit_drag(actor);
                    }
                }
                if go_to_page == Some(page) {
                    if let Some(y) = go_to_offset {
                        let target = Rect::from_min_size(
                            Pos2::new(rect.min.x, rect.min.y + y * scale),
                            Vec2::new(rect.width(), 1.0),
                        );
                        ui.scroll_to_rect(target, Some(egui::Align::TOP));
                    } else {
                        ui.scroll_to_rect(rect, Some(egui::Align::Center));
                    }
                }
                if !ui.clip_rect().intersects(rect) {
                    continue;
                }
                visible.insert(page);
                first_visible = first_visible.min(page);
                self.visible_page_rects.push((page, rect));
                let ctx = ui.ctx().clone();
                self.cache.ensure_page(
                    &ctx,
                    actor,
                    page,
                    Vec2::new(size.width, size.height),
                    rect,
                    ui.clip_rect(),
                    scale,
                    raster_scale,
                    self.generation,
                    self.content_generation,
                );
                self.draw_page(
                    ui,
                    rect,
                    page,
                    Vec2::new(size.width, size.height),
                    scale,
                    raster_scale,
                );
                self.draw_annotations(ui, rect, page, Vec2::new(size.width, size.height), scale);
                if self.edit_mode_active {
                    self.objects.paint(ui, page, rect, scale);
                }
                self.paint_markup_draft(ui, page, rect, Vec2::new(size.width, size.height), scale);
                ui.add_space(PAGE_GAP_PT);
            }
        });
        let scroll_offset = scroll_output.state.clamped_offset().y;
        let scrolled = (scroll_offset - self.scroll_offset).abs() > 0.5;
        self.scroll_offset = scroll_offset;
        self.horizontal_scroll_offset = scroll_output.state.clamped_offset().x;
        if first_visible < self.page_count() {
            self.current_page = first_visible;
        }
        if scrolled {
            self.page_indicator_page = self.current_page;
            self.page_indicator.show();
        }
        let mut visible_vec: Vec<usize> = visible.iter().copied().collect();
        visible_vec.sort_unstable();
        let visible_key = format!("{visible_vec:?}");
        if visible_key != self.last_visible_log {
            log::info!(
                "reader visible pages: {:?} current_page={} generation={}",
                visible_vec,
                self.current_page,
                self.generation
            );
            self.last_visible_log = visible_key;
        }
        self.cache.prune(&visible, self.generation);
        self.draw_fillsign_prompt(&ctx, actor);
        self.draw_form_editor(&ctx, actor);
        let overlay_action = self.overlays.ui(ui, actor);
        if self.overlays.take_markup_created() {
            self.clear_selection();
            self.annotations_pending = Some(actor.annotations());
        }
        if let Some(action) = overlay_action {
            self.pending_overlay_action = Some(action);
        }
        self.draw_page_indicator(ui, viewport);
    }

    fn draw_page_indicator(&mut self, ui: &mut Ui, viewport: Rect) {
        let alpha = self.page_indicator.opacity(ui.ctx());
        if alpha <= 0.0 {
            return;
        }
        let dark = ui.visuals().dark_mode;
        let total = self.page_count().max(1);
        let current = (self.page_indicator_page + 1).min(total);
        let rect = Rect::from_min_size(
            Pos2::new(
                viewport.max.x - PAGE_INDICATOR_INSET_X - PAGE_INDICATOR_WIDTH,
                viewport.max.y - PAGE_INDICATOR_INSET_Y - PAGE_INDICATOR_HEIGHT,
            ),
            Vec2::new(PAGE_INDICATOR_WIDTH, PAGE_INDICATOR_HEIGHT),
        );
        let over_page = self
            .visible_page_rects
            .iter()
            .any(|(_, page_rect)| page_rect.contains(rect.center()));
        let backdrop = if over_page {
            if dark { Color32::BLACK } else { Color32::WHITE }
        } else {
            ui.visuals().panel_fill
        };
        let fill = if dark {
            Color32::from_rgb(0x1C, 0x1C, 0x1E)
        } else {
            Color32::WHITE
        };
        let muted = if dark {
            Color32::from_rgb(0x98, 0x98, 0x9D)
        } else {
            Color32::from_rgb(0x6E, 0x6E, 0x73)
        };
        let fade = |color: Color32| {
            let blend = 1.0 - alpha;
            Color32::from_rgb(
                (color.r() as f32 * alpha + backdrop.r() as f32 * blend) as u8,
                (color.g() as f32 * alpha + backdrop.g() as f32 * blend) as u8,
                (color.b() as f32 * alpha + backdrop.b() as f32 * blend) as u8,
            )
        };
        let shadow = egui::epaint::Shadow {
            offset: [0, 1],
            blur: 6,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(0x03, 0x0E, 0x1A, (52.0 * alpha) as u8),
        };
        let shadow_radius = (PAGE_INDICATOR_RADIUS - shadow.blur as f32 * 0.5).max(0.0);
        ui.painter().add(shadow.as_shape(rect, shadow_radius));
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::centered_and_justified(egui::Direction::TopDown)),
            |ui| {
                egui::Frame::default()
                    .fill(fade(fill))
                    .corner_radius(PAGE_INDICATOR_RADIUS)
                    .show(ui, |ui| {
                        ui.centered_and_justified(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{current} / {total}"))
                                    .size(12.0)
                                    .color(fade(muted)),
                            );
                        });
                    });
            },
        );
    }

    fn draw_annotations(
        &self,
        ui: &mut Ui,
        page_rect: Rect,
        page: usize,
        page_size: Vec2,
        scale: f32,
    ) {
        let mut batch = PaintBatch::new();
        for annotation in self
            .annotations
            .iter()
            .filter(|annotation| annotation.page.0 as usize == page)
        {
            let color = annotation_color(annotation);
            let blend = PaintBlendMode::Multiply;
            match annotation.subtype {
                AnnotationSubtype::Highlight => {
                    for quad in &annotation.quads {
                        let points = quad_view_points(quad, page_rect, page_size, scale);
                        batch = batch.polygon(points, color, blend);
                    }
                }
                AnnotationSubtype::Underline
                | AnnotationSubtype::Strikeout
                | AnnotationSubtype::Squiggly => {
                    for quad in &annotation.quads {
                        let points = quad_view_points(quad, page_rect, page_size, scale);
                        let line = match annotation.subtype {
                            AnnotationSubtype::Underline => markup_line(&points, 0.92),
                            AnnotationSubtype::Strikeout => markup_line(&points, 0.5),
                            AnnotationSubtype::Squiggly => squiggly_line(&points),
                            _ => unreachable!(),
                        };
                        batch = batch.polyline(line, (2.0 * scale).max(1.0), color, blend);
                    }
                }
                AnnotationSubtype::Ink => {
                    if let Some(geometry) = self
                        .vector_geometry
                        .get(&(page, annotation.index))
                        .map(|entry| &entry.geometry)
                    {
                        if let VectorGeometry::Ink {
                            strokes,
                            stroke,
                            line_width,
                        } = geometry
                        {
                            let stroke_color = stroke
                                .map(|rgb| effective_color((rgb.r, rgb.g, rgb.b), annotation.alpha))
                                .unwrap_or(color);
                            let width = ((*line_width).max(0.5) * scale).max(1.0);
                            for stroke in strokes {
                                let points = stroke
                                    .iter()
                                    .map(|point| page_to_view(*point, page_rect, page_size, scale))
                                    .collect();
                                batch = batch.polyline(points, width, stroke_color, blend);
                            }
                        }
                    }
                }
                AnnotationSubtype::Square
                | AnnotationSubtype::Circle
                | AnnotationSubtype::Line
                | AnnotationSubtype::PolyLine
                | AnnotationSubtype::Polygon => {
                    if let Some(geometry) = self
                        .vector_geometry
                        .get(&(page, annotation.index))
                        .map(|entry| &entry.geometry)
                    {
                        if let VectorGeometry::Paths { paths, .. } = geometry {
                            for path in paths {
                                let points: Vec<Pos2> = path
                                    .points
                                    .iter()
                                    .map(|point| page_to_view(*point, page_rect, page_size, scale))
                                    .collect();
                                if path.has_fill && points.len() >= 3 {
                                    let fill = path.fill.unwrap_or(Rgb { r: 1.0, g: 1.0, b: 1.0 });
                                    let fill_color = effective_color(
                                        (fill.r, fill.g, fill.b),
                                        annotation.alpha,
                                    );
                                    batch = batch.polygon(points, fill_color, blend);
                                } else if path.has_stroke && points.len() >= 2 {
                                    let stroke =
                                        path.stroke.unwrap_or(Rgb { r: 0.0, g: 0.0, b: 0.0 });
                                    let stroke_color = effective_color(
                                        (stroke.r, stroke.g, stroke.b),
                                        annotation.alpha,
                                    );
                                    batch = batch.polyline(
                                        points,
                                        (path.line_width.max(0.5) * scale).max(1.0),
                                        stroke_color,
                                        blend,
                                    );
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        for hit in self.search_hits.iter().filter(|hit| hit.page.0 as usize == page) {
            let (origin, max_corner) = model_rect_corners(hit.rect);
            let min = page_to_view(origin, page_rect, page_size, scale);
            let max = page_to_view(max_corner, page_rect, page_size, scale);
            let focused = self
                .focused_search_hit
                .as_ref()
                .is_some_and(|(focused_page, focused_rect)| {
                    *focused_page == page && *focused_rect == hit.rect
                });
            batch = batch.quad(
                Rect::from_min_max(min, max),
                if focused {
                    Color32::from_rgb(255, 160, 40)
                } else {
                    Color32::from_rgb(255, 220, 80)
                },
                PaintBlendMode::Multiply,
            );
        }

        if let Some(selection) = self
            .selection
            .selection
            .as_ref()
            .filter(|selection| selection.page.0 as usize == page)
        {
            // `TextSelection.rects` are in top-left page space (see
            // `TextPage::selection_snapshot`), unlike search hits which are in
            // PDF's bottom-left space. Do not use `page_to_view` here.
            let mut screen_rects = Vec::with_capacity(selection.rects.len());
            for rect in &selection.rects {
                let screen = page_view_rect(*rect, page_rect, scale);
                screen_rects.push(screen);
                batch = batch.quad(
                    screen,
                    Color32::from_rgb(120, 180, 255),
                    PaintBlendMode::Multiply,
                );
            }
            crate::logger::selection_log_throttled(
                250,
                format_args!(
                    "paint_selection page={} page_rect={:?} scale={:.4} page_rects={:?} screen_rects={:?}",
                    page, page_rect, scale, selection.rects, screen_rects
                ),
            );
        }

        paint_batch(
            ui,
            Id::unique(IdSalt::new((
                "arc-pdf-annotations",
                page,
                self.generation,
            ))),
            page_rect,
            batch,
            self.target_format,
            "annotations",
        );
    }

    fn draw_page(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        page: usize,
        page_size: Vec2,
        scale: f32,
        raster_scale: f32,
    ) {
        let painter = ui.painter();
        let page_bg = if ui.visuals().dark_mode {
            Color32::BLACK
        } else {
            Color32::WHITE
        };
        let shadow = egui::Shadow {
            offset: [0, 1],
            blur: 6,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(0x03, 0x0E, 0x1A, 52),
        };
        painter.add(shadow.as_shape(rect, 0.0));
        painter.rect_filled(rect, 0.0, page_bg);

        let Some(entry) = self.cache.pages.get_mut(&page) else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Rendering…",
                egui::FontId::default(),
                ui.visuals().weak_text_color(),
            );
            return;
        };
        if entry.generation != self.generation || (entry.scale - raster_scale).abs() > 0.005 {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Rendering…",
                egui::FontId::default(),
                ui.visuals().weak_text_color(),
            );
        }

        if entry.tiled {
            // Keep the last whole-page raster as a base picture while visible-area
            // detail tiles render, matching pdfcraft's picture/detail layering.
            if let Some(handle) = &entry.handle {
                painter.image(
                    handle.id(),
                    rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            let (cols, rows) = tile_grid(page_size, raster_scale);
            let mut drawn = 0usize;
            for row in 0..rows {
                for col in 0..cols {
                    let tile_rect = page_rect_for_tile(
                        rect,
                        page_size,
                        scale,
                        raster_scale,
                        col,
                        row,
                    );
                    if let Some(tile) = entry.tiles.get(&(col, row)) {
                        if tile.scale == raster_scale
                            && tile.generation == self.generation
                        {
                            if let Some(handle) = &tile.handle {
                                painter.image(
                                    handle.id(),
                                    tile_rect,
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                                drawn += 1;
                            }
                        }
                    }
                }
            }
            crate::logger::selection_log_throttled(
                500,
                format_args!(
                    "draw_tiles page={page} grid={cols}x{rows} cached={} drawn={drawn} gen={}/{} scale={scale:.3} raster_scale={raster_scale:.3} rect={rect:?}",
                    entry.tiles.len(),
                    entry.generation,
                    self.generation
                ),
            );
        } else if let Some(handle) = &entry.handle {
            painter.image(
                handle.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
    }
}

struct PendingWhole {
    receiver: oneshot::Receiver<Result<Raster, ActorError>>,
    guard: RenderGuard,
}

struct PendingTile {
    receiver: oneshot::Receiver<Result<Option<Raster>, ActorError>>,
    guard: RenderGuard,
}

struct TileTexture {
    handle: Option<TextureHandle>,
    pending: Option<PendingTile>,
    scale: f32,
    generation: u64,
    last_used: u64,
}

struct PageEntry {
    handle: Option<TextureHandle>,
    handle_scale: f32,
    pending: Option<PendingWhole>,
    tiles: HashMap<(u32, u32), TileTexture>,
    tiled: bool,
    scale: f32,
    generation: u64,
    last_used: u64,
}

impl Default for PageEntry {
    fn default() -> Self {
        Self {
            handle: None,
            handle_scale: 0.0,
            pending: None,
            tiles: HashMap::new(),
            tiled: false,
            scale: 1.0,
            generation: 0,
            last_used: 0,
        }
    }
}

#[derive(Default)]
struct PageTextureCache {
    pages: HashMap<usize, PageEntry>,
    clock: u64,
    extracted_images: Vec<TextureHandle>,
}

impl PageTextureCache {
    fn store_extracted_image(&mut self, ctx: &Context, raster: &arc_pdfium::Raster) {
        let image = crate::navigation::raster_image(raster);
        let texture = load_bounded_texture(
            ctx,
            format!("extracted-image-{}", self.extracted_images.len()),
            image,
        );
        self.extracted_images.push(texture);
        if self.extracted_images.len() > 12 {
            let _ = self.extracted_images.remove(0);
        }
    }

    fn invalidate_generation(&mut self, _generation: u64) {
        for entry in self.pages.values_mut() {
            if let Some(pending) = entry.pending.take() {
                pending.guard.set(false);
            }
            for tile in entry.tiles.values_mut() {
                if let Some(pending) = tile.pending.take() {
                    pending.guard.set(false);
                }
            }
        }
    }

    fn ensure_page(
        &mut self,
        ctx: &Context,
        actor: &PdfiumActor,
        page: usize,
        page_size: Vec2,
        page_rect: Rect,
        clip: Rect,
        layout_scale: f32,
        scale: f32,
        generation: u64,
        content_generation: u64,
    ) {
        self.clock += 1;
        let tiled = needs_tiles(page_size, scale);
        let entry = self.pages.entry(page).or_default();
        entry.last_used = self.clock;

        if entry.scale != scale || entry.generation != generation || entry.tiled != tiled {
            if let Some(pending) = entry.pending.take() {
                pending.guard.set(false);
            }
            for tile in entry.tiles.values_mut() {
                if let Some(pending) = tile.pending.take() {
                    pending.guard.set(false);
                }
            }
            // Tiles are keyed by scale/generation; stale handles drawn at the
            // new layout scale are misaligned. Drop them and show the whole-page
            // base picture until visible-area tiles are re-rendered.
            entry.tiles.clear();
            entry.scale = scale;
            entry.generation = generation;
            entry.tiled = tiled;
        }

        if tiled {
            self.ensure_tiles(
                ctx,
                actor,
                page,
                page_size,
                page_rect,
                clip,
                layout_scale,
                scale,
                generation,
                content_generation,
            );
        } else {
            self.ensure_whole(ctx, actor, page, scale, generation, content_generation);
        }
    }

    fn ensure_whole(
        &mut self,
        ctx: &Context,
        actor: &PdfiumActor,
        page: usize,
        scale: f32,
        generation: u64,
        content_generation: u64,
    ) {
        let entry = self.pages.get_mut(&page).expect("page entry");
        if entry.handle.is_some() && (entry.handle_scale - scale).abs() <= 0.005 {
            return;
        }
        if entry.pending.is_none() {
            log::info!(
                "page render request: page={} scale={:.3} generation={} content_generation={}",
                page,
                scale,
                generation,
                content_generation
            );
            let guard =
                RenderGuard::with_generation(true, ContentGeneration(content_generation));
            let receiver = actor.render_page(PageId(page as u32), scale, guard.clone());
            entry.pending = Some(PendingWhole { receiver, guard });
        }
        let Some(mut pending) = entry.pending.take() else {
            return;
        };
        match pending.receiver.try_recv() {
            Ok(Some(Ok(raster))) => {
                log::info!(
                    "page texture ready: page={} raster={}x{} stride={} scale={:.3}",
                    page,
                    raster.width,
                    raster.height,
                    raster.stride,
                    scale
                );
                let image = raster_to_color_image(&raster);
                entry.handle = Some(load_bounded_texture(
                    ctx,
                    format!("arc-pdf-page-{page}-{generation}"),
                    image,
                ));
                entry.handle_scale = scale;
            }
            Ok(Some(Err(error))) => {
                log::error!("page render failed: page={} error={error}", page);
                entry.pending = Some(pending);
            }
            Ok(None) => entry.pending = Some(pending),
            Err(_) => {}
        }
    }

    fn ensure_tiles(
        &mut self,
        ctx: &Context,
        actor: &PdfiumActor,
        page: usize,
        page_size: Vec2,
        page_rect: Rect,
        clip: Rect,
        layout_scale: f32,
        scale: f32,
        generation: u64,
        content_generation: u64,
    ) {
        let (cols, rows) = tile_grid(page_size, scale);
        // Only request tiles intersecting the viewport (plus one tile of prefetch).
        // Requesting the full grid floods the worker queue at high zoom and lets
        // the bounded tile cache evict the tiles actually on screen.
        let prefetch = (TILE_PX / scale.max(f32::EPSILON)) * layout_scale;
        let clip = Rect::from_min_max(
            Pos2::new(clip.min.x - prefetch, clip.min.y - prefetch),
            Pos2::new(clip.max.x + prefetch, clip.max.y + prefetch),
        );
        for row in 0..rows {
            for col in 0..cols {
                let screen_rect =
                    page_rect_for_tile(page_rect, page_size, layout_scale, scale, col, row);
                if !screen_rect.intersects(clip) {
                    continue;
                }
                let key = (col, row);
                let entry = self.pages.get_mut(&page).expect("page entry");
                let tile = entry.tiles.entry(key).or_insert_with(|| TileTexture {
                    handle: None,
                    pending: None,
                    scale,
                    generation,
                    last_used: self.clock,
                });
                tile.last_used = self.clock;
                if tile.scale != scale || tile.generation != generation {
                    if let Some(pending) = tile.pending.take() {
                        pending.guard.set(false);
                    }
                    tile.scale = scale;
                    tile.generation = generation;
                }
                if tile.handle.is_some() {
                    continue;
                }
                if tile.pending.is_none() {
                    log::info!(
                        "tile render request: page={} tile=({col},{row}) scale={:.3} generation={}",
                        page,
                        scale,
                        generation
                    );
                    let rect = tile_page_rect(page_size, scale, col, row);
                    let guard =
                        RenderGuard::with_generation(true, ContentGeneration(content_generation));
                    let receiver =
                        actor.render_region(PageId(page as u32), rect, scale, guard.clone());
                    tile.pending = Some(PendingTile { receiver, guard });
                }
                let mut pending = tile.pending.take().expect("tile pending");
                match pending.receiver.try_recv() {
                    Ok(Some(Ok(Some(raster)))) => {
                        log::info!(
                            "tile texture ready: page={} tile=({col},{row}) raster={}x{}",
                            page,
                            raster.width,
                            raster.height
                        );
                        let image = raster_to_color_image(&raster);
                        tile.handle = Some(load_bounded_texture(
                            ctx,
                            format!("arc-pdf-tile-{page}-{col}-{row}-{generation}"),
                            image,
                        ));
                    }
                    Ok(Some(Ok(None))) => {}
                    Ok(Some(Err(error))) => {
                        log::error!("tile render failed: page={} tile=({col},{row}) error={error}", page);
                        tile.pending = Some(pending);
                    }
                    Ok(None) => tile.pending = Some(pending),
                    Err(_) => {}
                }
            }
        }
    }

    fn prune(&mut self, visible: &HashSet<usize>, _generation: u64) {
        let keep: HashSet<usize> = visible
            .iter()
            .flat_map(|page| [page.saturating_sub(1), *page, page.saturating_add(1)])
            .collect();
        self.pages.retain(|page, _| keep.contains(page));

        let mut pages: Vec<(u64, usize)> = self
            .pages
            .iter()
            .map(|(page, entry)| (entry.last_used, *page))
            .collect();
        pages.sort_unstable();
        while pages.len() > MAX_PAGE_TEXTURES {
            let (_, page) = pages.remove(0);
            self.pages.remove(&page);
        }

        let mut tiles: Vec<(u64, usize, (u32, u32))> = self
            .pages
            .iter()
            .flat_map(|(page, entry)| {
                entry
                    .tiles
                    .iter()
                    .map(move |(key, tile)| (tile.last_used, *page, *key))
            })
            .collect();
        tiles.sort_unstable();
        while tiles.len() > MAX_TILE_TEXTURES {
            let (_, page, key) = tiles.remove(0);
            if let Some(entry) = self.pages.get_mut(&page) {
                if let Some(tile) = entry.tiles.get_mut(&key) {
                    if let Some(pending) = tile.pending.take() {
                        pending.guard.set(false);
                    }
                }
                entry.tiles.remove(&key);
            }
        }
    }
}

fn needs_tiles(page_size: Vec2, raster_scale: f32) -> bool {
    page_size.x * raster_scale > MAX_WHOLE_PAGE_PX || page_size.y * raster_scale > MAX_WHOLE_PAGE_PX
}

fn tile_grid(page_size: Vec2, raster_scale: f32) -> (u32, u32) {
    let tile_pt = TILE_PX / raster_scale.max(f32::EPSILON);
    let cols = ((page_size.x / tile_pt).ceil() as u32).max(1);
    let rows = ((page_size.y / tile_pt).ceil() as u32).max(1);
    (cols, rows)
}

fn tile_page_rect(page_size: Vec2, raster_scale: f32, col: u32, row: u32) -> arc_pdf_model::Rect {
    let tile_pt = TILE_PX / raster_scale.max(f32::EPSILON);
    let x0 = col as f32 * tile_pt;
    let y0 = row as f32 * tile_pt;
    let x1 = (x0 + tile_pt).min(page_size.x);
    let y1 = (y0 + tile_pt).min(page_size.y);
    arc_pdf_model::Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

fn page_rect_for_tile(
    page_rect: Rect,
    page_size: Vec2,
    layout_scale: f32,
    raster_scale: f32,
    col: u32,
    row: u32,
) -> Rect {
    let tile_pt = TILE_PX / raster_scale.max(f32::EPSILON);
    let x0 = col as f32 * tile_pt;
    let y0 = row as f32 * tile_pt;
    let x1 = (x0 + tile_pt).min(page_size.x);
    let y1 = (y0 + tile_pt).min(page_size.y);
    Rect::from_min_max(
        Pos2::new(page_rect.min.x + x0 * layout_scale, page_rect.min.y + y0 * layout_scale),
        Pos2::new(page_rect.min.x + x1 * layout_scale, page_rect.min.y + y1 * layout_scale),
    )
}

fn annotation_color(annotation: &AnnotationSnapshot) -> Color32 {
    effective_color(annotation.color, annotation.alpha)
}

fn effective_color(rgb: (f32, f32, f32), alpha: f32) -> Color32 {
    let alpha = alpha.clamp(0.0, 1.0);
    let channel = |value: f32| ((1.0 - alpha * (1.0 - value.clamp(0.0, 1.0))) * 255.0) as u8;
    Color32::from_rgb(channel(rgb.0), channel(rgb.1), channel(rgb.2))
}

fn model_rect_corners(
    rect: arc_pdf_model::Rect,
) -> (arc_pdf_model::Vec2, arc_pdf_model::Vec2) {
    let max = arc_pdf_model::Vec2::new(
        rect.origin.x + rect.size.width,
        rect.origin.y + rect.size.height,
    );
    (rect.origin, max)
}

fn screen_to_page_point(point: Pos2, page_rect: Rect, scale: f32) -> arc_pdf_model::Vec2 {
    arc_pdf_model::Vec2::new(
        (point.x - page_rect.min.x) / scale.max(f32::EPSILON),
        (point.y - page_rect.min.y) / scale.max(f32::EPSILON),
    )
}

fn page_to_view(point: arc_pdf_model::Vec2, page_rect: Rect, page_size: Vec2, scale: f32) -> Pos2 {
    Pos2::new(
        page_rect.min.x + point.x * scale,
        page_rect.min.y + (page_size.y - point.y) * scale,
    )
}

fn page_view_rect(rect: arc_pdf_model::Rect, page_rect: Rect, scale: f32) -> Rect {
    Rect::from_min_size(
        Pos2::new(
            page_rect.min.x + rect.origin.x * scale,
            page_rect.min.y + rect.origin.y * scale,
        ),
        Vec2::new(rect.size.width * scale, rect.size.height * scale),
    )
}

fn quad_view_points(quad: &[f32; 8], page_rect: Rect, page_size: Vec2, scale: f32) -> Vec<Pos2> {
    (0..4)
        .map(|index| {
            page_to_view(
                arc_pdf_model::Vec2::new(quad[index * 2], quad[index * 2 + 1]),
                page_rect,
                page_size,
                scale,
            )
        })
        .collect()
}

fn markup_line(points: &[Pos2], ratio: f32) -> Vec<Pos2> {
    if points.len() != 4 {
        return Vec::new();
    }
    let left = points[0].lerp(points[3], ratio);
    let right = points[1].lerp(points[2], ratio);
    vec![left, right]
}

fn squiggly_line(points: &[Pos2]) -> Vec<Pos2> {
    if points.len() != 4 {
        return Vec::new();
    }
    let left = points[0].lerp(points[3], 0.5);
    let right = points[1].lerp(points[2], 0.5);
    let dx = right.x - left.x;
    let dy = right.y - left.y;
    let length = (dx * dx + dy * dy).sqrt();
    let steps = ((length / 6.0).ceil() as usize).clamp(2, 80);
    let nx = if length > f32::EPSILON { -dy / length } else { 0.0 };
    let ny = if length > f32::EPSILON { dx / length } else { 0.0 };
    (0..=steps)
        .map(|step| {
            let t = step as f32 / steps as f32;
            let amplitude = if step % 2 == 0 { 2.0 } else { -2.0 };
            Pos2::new(
                left.x + dx * t + nx * amplitude,
                left.y + dy * t + ny * amplitude,
            )
        })
        .collect()
}

fn raster_to_color_image(raster: &Raster) -> ColorImage {
    let stride = raster.stride.unsigned_abs() as usize;
    let row_bytes = raster.width.saturating_mul(4);
    let mut pixels = Vec::with_capacity(raster.width.saturating_mul(raster.height));
    for y in 0..raster.height {
        let start = y.saturating_mul(stride);
        let end = start.saturating_add(row_bytes).min(raster.pixels.len());
        if start >= end {
            pixels.resize(pixels.len() + raster.width, Color32::WHITE);
            continue;
        }
        // PDFium renders into FPDFBitmap_BGRA; egui ColorImage expects RGBA.
        for bgra in raster.pixels[start..end].chunks_exact(4) {
            pixels.push(Color32::from_rgba_unmultiplied(
                bgra[2], bgra[1], bgra[0], bgra[3],
            ));
        }
    }
    ColorImage::new([raster.width, raster.height], pixels)
}

pub(crate) fn load_bounded_texture(
    ctx: &Context,
    name: impl Into<String>,
    image: ColorImage,
) -> TextureHandle {
    let name = name.into();
    let image = bound_color_image(&name, image);
    ctx.load_texture(name, image, TextureOptions::LINEAR)
}

fn bound_color_image(name: &str, image: ColorImage) -> ColorImage {
    let [w, h] = image.resolution();
    if w <= MAX_TEXTURE_DIM && h <= MAX_TEXTURE_DIM {
        return image;
    }
    let scale = MAX_TEXTURE_DIM as f32 / w.max(h) as f32;
    let new_w = ((w as f32 * scale).floor() as usize).max(1);
    let new_h = ((h as f32 * scale).floor() as usize).max(1);
    log::error!(
        "texture {name} exceeds wgpu limit ({w}x{h} > {MAX_TEXTURE_DIM}); downscaling to {new_w}x{new_h}"
    );
    downscale_color_image(image, new_w, new_h)
}

fn downscale_color_image(image: ColorImage, width: usize, height: usize) -> ColorImage {
    let [sw, sh] = image.resolution();
    let pixels = image.pixels();
    let x_scale = sw as f64 / width as f64;
    let y_scale = sh as f64 / height as f64;
    let mut out = Vec::with_capacity(width * height);
    for y in 0..height {
        let y0 = (y as f64 * y_scale).floor() as usize;
        let y1 = (((y + 1) as f64 * y_scale).ceil() as usize)
            .min(sh)
            .max(y0 + 1);
        for x in 0..width {
            let x0 = (x as f64 * x_scale).floor() as usize;
            let x1 = (((x + 1) as f64 * x_scale).ceil() as usize)
                .min(sw)
                .max(x0 + 1);
            let mut r = 0u64;
            let mut g = 0u64;
            let mut b = 0u64;
            let mut a = 0u64;
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let p = pixels[sy * sw + sx];
                    r += p.r() as u64;
                    g += p.g() as u64;
                    b += p.b() as u64;
                    a += p.a() as u64;
                }
            }
            let count = ((x1 - x0) * (y1 - y0)) as u64;
            out.push(Color32::from_rgba_unmultiplied(
                (r / count) as u8,
                (g / count) as u8,
                (b / count) as u8,
                (a / count) as u8,
            ));
        }
    }
    ColorImage::new([width, height], out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_pages_use_tiles() {
        assert!(!needs_tiles(Vec2::new(600.0, 800.0), 2.0));
        assert!(needs_tiles(Vec2::new(600.0, 800.0), 20.0));
        // Exactly at the wgpu 8192 limit, ceil() rounding can push a raster
        // over the limit, so tiling must already kick in.
        assert!(needs_tiles(Vec2::new(512.0, 512.0), 16.0));
        assert!(needs_tiles(Vec2::new(576.0, 792.0), 16.0));
    }

    #[test]
    fn oversized_textures_are_bounded() {
        let huge = ColorImage::new([9000, 4], vec![Color32::WHITE; 9000 * 4]);
        let bounded = bound_color_image("test", huge);
        let [w, h] = bounded.resolution();
        assert!(w <= MAX_TEXTURE_DIM && h <= MAX_TEXTURE_DIM);
        assert_eq!(w, MAX_TEXTURE_DIM);
        assert_eq!(bounded.pixels().len(), w * h);

        let small = ColorImage::new([64, 32], vec![Color32::RED; 64 * 32]);
        let unchanged = bound_color_image("small", small);
        assert_eq!(unchanged.resolution(), [64, 32]);
    }

    #[test]
    fn tile_grid_covers_page() {
        let (cols, rows) = tile_grid(Vec2::new(2000.0, 3000.0), 1.0);
        assert_eq!(cols, 2);
        assert_eq!(rows, 3);
    }

    #[test]
    fn tile_page_rect_uses_extent_not_corner() {
        let page_size = Vec2::new(612.0, 792.0);
        let raster_scale = 16.0;
        let (cols, rows) = tile_grid(page_size, raster_scale);
        assert_eq!((cols, rows), (10, 13));
        for row in 0..rows {
            for col in 0..cols {
                let rect = tile_page_rect(page_size, raster_scale, col, row);
                assert!(rect.size.width * raster_scale <= TILE_PX + 1.0);
                assert!(rect.size.height * raster_scale <= TILE_PX + 1.0);
                assert!(rect.origin.x + rect.size.width <= page_size.x + 1e-4);
                assert!(rect.origin.y + rect.size.height <= page_size.y + 1e-4);
            }
        }
        let first = tile_page_rect(page_size, raster_scale, 0, 0);
        assert!((first.size.width * raster_scale - TILE_PX).abs() < 1e-3);
        let last = tile_page_rect(page_size, raster_scale, cols - 1, rows - 1);
        assert!(last.size.width > 0.0 && last.size.height > 0.0);
    }

    #[test]
    fn selection_rect_maps_top_left_to_screen_without_flipping_y() {
        let page_rect = Rect::from_min_size(Pos2::new(24.0, 10.0), Vec2::new(600.0, 800.0));
        let scale = 2.0;
        // TextSelection.rects are top-left page coordinates (36.55, 35.16).
        let selection = arc_pdf_model::Rect::new(36.55, 35.16, 148.5, 6.97);
        let screen = page_view_rect(selection, page_rect, scale);
        assert!((screen.min.x - (24.0 + 36.55 * 2.0)).abs() < 1e-3);
        assert!((screen.min.y - (10.0 + 35.16 * 2.0)).abs() < 1e-3);
        assert!((screen.max.x - screen.min.x - 148.5 * 2.0).abs() < 1e-3);
        assert!((screen.max.y - screen.min.y - 6.97 * 2.0).abs() < 1e-3);
        // Search hits use bottom-left PDF coordinates and still flip via page_to_view.
        let flipped = page_to_view(
            arc_pdf_model::Vec2::new(36.55, 35.16),
            page_rect,
            Vec2::new(300.0, 400.0),
            scale,
        );
        assert!((flipped.y - (10.0 + (400.0 - 35.16) * 2.0)).abs() < 1e-3);
    }

    #[test]
    fn raster_conversion_respects_stride() {
        let raster = Raster {
            width: 2,
            height: 2,
            stride: 12,
            // BGRA bytes from PDFium: red = [0, 0, 255, 255], blue = [255, 0, 0, 255].
            pixels: vec![
                0, 0, 255, 255, 0, 255, 0, 255, 9, 9, 9, 9, 255, 0, 0, 255, 255, 255, 255, 255,
                9, 9, 9, 9,
            ],
        };
        let image = raster_to_color_image(&raster);
        assert_eq!(image.resolution(), [2, 2]);
        assert_eq!(image.pixels()[0], Color32::RED);
        assert_eq!(image.pixels()[2], Color32::BLUE);
    }

    #[test]
    fn drag_selects_text_through_egui_pointer_flow() {
        use egui::{Event, PointerButton, RawInput};

        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/smoke.pdf");
        let actor = PdfiumActor::spawn_thread();
        let info = futures::executor::block_on(actor.open(&fixture))
            .expect("actor open")
            .expect("document info");
        let mut reader = ReaderState::new(info, &actor, TextureFormat::Rgba8Unorm);
        let ctx = Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 900.0));
        let path = fixture.as_path();

        fn frame(
            reader: &mut ReaderState,
            actor: &PdfiumActor,
            ctx: &Context,
            path: &std::path::Path,
            screen: Rect,
            events: Vec<Event>,
        ) {
            let mut input = RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            input.events = events;
            let mut output = ctx.run_ui(input, |ui| {
                reader.draw(ui, actor, path);
            });
            output.textures_delta.clear();
        }

        frame(&mut reader, &actor, &ctx, path, screen, Vec::new());
        let initial = futures::executor::block_on(actor.select_text(PageId(0), 0, 5, 1, false))
            .expect("select_text")
            .expect("selection snapshot")
            .expect("non-empty selection");
        let quad = *initial.rects.first().expect("first line box");
        let (_, page_rect) = *reader
            .visible_page_rects
            .iter()
            .find(|(page, _)| *page == 0)
            .expect("page 0 visible");
        let page_size = reader.info.page_sizes[0];
        let scale = page_rect.width() / page_size.width.max(1.0);
        let to_screen = |x: f32, y: f32| {
            Pos2::new(
                page_rect.min.x + x * scale,
                page_rect.min.y + y * scale,
            )
        };
        let press = to_screen(
            quad.origin.x + 2.0,
            quad.origin.y + quad.size.height * 0.5,
        );
        let release = to_screen(
            quad.origin.x + quad.size.width - 2.0,
            quad.origin.y + quad.size.height * 0.5,
        );

        let press_event = |pos: Pos2, pressed: bool| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![Event::PointerMoved(press), press_event(press, true)],
        );
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![Event::PointerMoved(release)],
        );
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![press_event(release, false)],
        );
        for _ in 0..40 {
            if reader.selected_text().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            frame(&mut reader, &actor, &ctx, path, screen, Vec::new());
        }
        assert!(
            reader.selected_text().is_some_and(|text| !text.is_empty()),
            "drag should produce a non-empty text selection"
        );
        assert!(reader.selection.committed, "selection should be committed");
    }
}
