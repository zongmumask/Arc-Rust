mod input;

use arc_pdf_model::{ContentGeneration, PageId, TextSelection};
use arc_pdf_search::TextSearchHit;
use arc_pdf_worker::{
    ActorError, AffectedPages, DocumentInfo, EditImpact, PdfiumActor, PendingEditOutcome,
    RenderGuard, Scope,
};
use arc_pdfium::{
    AnnotationSnapshot, AnnotationSubtype, AnnotationVectorSnapshot, LinkSnapshot, Raster, Rgb,
    VectorGeometry,
};
use egui::{
    Color32, ColorImage, Context, CursorIcon, FontId, Id, IdSalt, Pos2, Rect, Sense, Shape,
    Stroke, TextureHandle, TextureOptions, Ui, Vec2,
};
use futures::channel::oneshot;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::paint::{paint_batch, PaintBatch, PaintBlendMode, TextureFormat};
use crate::pending_edit::{
    CompletedEdit, EditFailure, EditId, EditKind, EditRequest, EditValue, PendingEditQueue,
    PreviewToken,
};

const MAX_PAGE_TEXTURES: usize = 6;
const MAX_TILE_TEXTURES: usize = 128;
// wgpu's default max_texture_dimension_2d is 8192; leave headroom for ceil()
// rounding in the PDFium rasterizer before deciding a page fits in one texture.
const MAX_WHOLE_PAGE_PX: f32 = 8064.0;
const MAX_TEXTURE_DIM: usize = 8192;
const TILE_PX: f32 = 1024.0;
const PAGE_GAP_PT: f32 = 8.0;
/// egui's default `item_spacing.y` in the reader's vertical layout. Every page
/// advances the cursor by `PAGE_GAP_PT + item_spacing.y`, so save/restore must
/// use the same value as the layout.
const DEFAULT_ITEM_SPACING_Y: f32 = 4.0;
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
// macOS Constants: hover dashed outline + note bubble (PageView.showHoverDashedOutline).
const HOVER_DASH: [f32; 2] = [4.0, 2.0];
const HOVER_BORDER_WIDTH: f32 = 0.6;
const HOVER_CORNER_RADIUS: f32 = 3.0;
const HOVER_ANNOT_MARGIN: f32 = 5.0;
const HOVER_STAMP_INSET: f32 = 6.0;
const HOVER_BUBBLE_PAD: f32 = 6.0;
const HOVER_BUBBLE_TAIL: f32 = 4.0;
const HOVER_BUBBLE_GAP: f32 = 1.0;
const HOVER_BUBBLE_MAX_WIDTH: f32 = 300.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoomMode {
    FitWidth,
    FitPage,
    Absolute,
}

pub struct ReaderState {
    info: DocumentInfo,
    /// Cumulative raw page heights in f64, so page y offsets are computed by
    /// one multiplication instead of accumulating f32 cursor drift over 1000+
    /// pages (which makes zoom jitter and breaks save/restore round-trips).
    page_prefix_height: Vec<f64>,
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
    pub annotations_changed: bool,
    /// Web links + /Link annotations, loaded only for visible pages.
    links: Vec<LinkSnapshot>,
    links_pending: HashMap<usize, oneshot::Receiver<Result<Vec<LinkSnapshot>, ActorError>>>,
    linked_pages: HashSet<usize>,
    /// Per-page `cropBoxOffset` (macOS `Page.cropBoxOffset`), loaded on demand.
    crop_offsets: HashMap<usize, (f32, f32)>,
    crop_offset_pending: HashMap<usize, oneshot::Receiver<Result<(f32, f32), ActorError>>>,
    document_id: u64,
    annotations_revision: u64,
    hit_index: input::PageHitIndex,
    form_index: input::FormHitIndex,
    text_index_pending: HashMap<usize, oneshot::Receiver<Result<arc_pdf_model::TextModel, ActorError>>>,
    form_index_pending: HashMap<usize, oneshot::Receiver<Result<Vec<arc_pdfium::FormWidgetInfo>, ActorError>>>,
    loaded_text_pages: HashSet<usize>,
    loaded_form_pages: HashSet<usize>,
    pending_hit: Option<input::PendingHit>,
    pointer_press: Option<PointerPress>,
    pending_form_probe: Option<PendingFormProbe>,
    last_click: Option<(Pos2, f64, u32)>,
    frame_cursor: Option<(input::PageCursor, bool)>,
    floating_rects: Vec<Rect>,
    page_ids: HashSet<Id>,
    /// Single hover hit-test cache, mirroring macOS `ReadToolController.cachedElement`.
    cached_element: HoverElement,
    cached_element_point: Option<(usize, arc_pdf_model::Vec2)>,
    vector_geometry: HashMap<(usize, usize), AnnotationVectorSnapshot>,
    vector_dirty: HashSet<(usize, usize)>,
    /// Cached /AP bitmaps for macOS's bitmap-rendered annotation subtypes.
    annotation_appearances: HashMap<(usize, usize), AnnotationAppearanceEntry>,
    /// Monotonic GPU texture key for each newly rendered annotation appearance.
    appearance_key_seq: u64,
    geometry_pending: HashMap<
        (usize, usize),
        oneshot::Receiver<Result<Option<AnnotationVectorSnapshot>, ActorError>>,
    >,
    search_hits: Vec<TextSearchHit>,
    focused_search_hit: Option<(usize, arc_pdf_model::Rect)>,
    selection: SelectionState,
    selection_pending: Option<SelectionRequest>,
    hover_token: u64,
    last_hover_point: Option<(usize, i32, i32)>,
    hover_pending: Option<(u64, input::HitRevision, oneshot::Receiver<Result<Option<usize>, ActorError>>)>,
    hover_text_hint: Option<bool>,
    pending_link_click: Option<(Pos2, arc_pdfium::LinkTarget)>,
    current_page: usize,
    last_visible_log: String,
    scroll_offset: f32,
    horizontal_scroll_offset: f32,
    /// Command/Control+wheel zoom owed over the next few frames (pdfcraft's `WheelZoomEase`).
    wheel_zoom: WheelZoomEase,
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
    pending_markup_click: Option<(usize, usize, Pos2)>,
    ink_drag: Option<(usize, usize, Pos2, Vec2)>,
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
    work_mode: crate::pdf_toolbar::WorkMode,
    pub objects: crate::edit_objects::ObjectEditState,
    pub last_status: Option<String>,
    pub overlays: crate::overlays::OverlayState,
    pub pending_overlay_action: Option<crate::overlays::OverlayAction>,
    pub pending_edits: PendingEditQueue,
    pub pending_page_edit_completions: Vec<CompletedEdit>,
    pub pending_edit_applied: Vec<EditId>,
    pub pending_edit_messages: Vec<String>,
    pending_create_text: Option<(usize, arc_pdf_model::Vec2)>,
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

/// A Command/Control+wheel notch's zoom paid out over the passes after it, as
/// pdfcraft's `WheelZoomEase` does: one quarter second to reach 90% of what is
/// owed, anchored at the pointer of the latest notch, so a notch never jumps
/// the scale by 25% in a single frame.
#[derive(Clone, Copy, Debug, Default)]
struct WheelZoomEase {
    /// Zoom still owed, as the natural log of its factor.
    owed: f64,
    /// Screen point the zoom keeps still: the pointer of the latest notch.
    anchor: Pos2,
    /// Pass clock of the last payment.
    paid_at: f64,
}

impl WheelZoomEase {
    const SLIVER: f64 = 0.005;
    const LONGEST_STEP: f64 = 0.1;
    /// Cap one burst's owed zoom (ln factor) and one frame's payment: macOS can
    /// deliver a 6-line wheel event in a single frame, which would otherwise
    /// jump the scale by 2-3x and push the scroll offset past the content edge.
    const MAX_OWED: f64 = 0.35;
    const MAX_STEP: f64 = 0.12;

    fn feed(&mut self, factor: f64, anchor: Pos2, now: f64, frame_dt: f64) {
        let log = factor.ln();
        if !log.is_finite() || log == 0.0 {
            return;
        }
        if self.owed == 0.0 {
            let back = if frame_dt.is_finite() {
                frame_dt.clamp(0.0, Self::LONGEST_STEP)
            } else {
                0.0
            };
            self.paid_at = now - back;
        }
        self.owed = (self.owed + log).clamp(-Self::MAX_OWED, Self::MAX_OWED);
        self.anchor = anchor;
    }

    fn step(&mut self, now: f64) -> Option<(f64, Pos2)> {
        if self.owed == 0.0 {
            return None;
        }
        let dt = if (now - self.paid_at).is_finite() {
            (now - self.paid_at).clamp(0.0, Self::LONGEST_STEP)
        } else {
            0.0
        };
        self.paid_at = now;
        let pay = if self.owed.abs() < Self::SLIVER {
            self.owed
        } else {
            self.owed * (1.0 - 0.1_f64.powf(dt / Self::LONGEST_STEP))
        };
        let pay = pay.clamp(-Self::MAX_STEP, Self::MAX_STEP);
        if pay == 0.0 || !pay.is_finite() {
            return None;
        }
        self.owed -= pay;
        Some((pay.exp(), self.anchor))
    }

    fn owes(&self) -> bool {
        self.owed != 0.0
    }

    fn stop(&mut self) {
        self.owed = 0.0;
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

/// Element hit-test result cached by hover detection, mirroring macOS
/// `PDFElement` consumed by `ReadToolController.cursor(for:in:)`.
/// Form widgets are intentionally not handled yet.
#[derive(Clone, Debug, PartialEq)]
enum HoverElement {
    None,
    Text,
    Link,
    Annotation(ReadHover),
}

/// Hovered annotation snapshot used for read-mode cursor + dashed hover card.
/// Mirrors macOS `ReadToolController.handleMouseMoved` / `PageView.showHoverDashedOutline`.
#[derive(Clone, Debug, PartialEq)]
struct ReadHover {
    page: usize,
    index: usize,
    subtype: AnnotationSubtype,
    /// Top-left page rect (same space as `AnnotationSnapshot::rect`).
    rect: arc_pdf_model::Rect,
    quads: Vec<[f32; 8]>,
    contents: String,
    color: (f32, f32, f32),
}

impl ReadHover {
    fn from_annotation(page: usize, annot: &AnnotationSnapshot) -> Self {
        Self {
            page,
            index: annot.index,
            subtype: annot.subtype,
            rect: annot.rect,
            quads: annot.quads.clone(),
            contents: annot.contents.trim().to_owned(),
            color: annot.color,
        }
    }

    fn shows_outline(&self) -> bool {
        matches!(
            self.subtype,
            AnnotationSubtype::Text
                | AnnotationSubtype::FreeText
                | AnnotationSubtype::Highlight
                | AnnotationSubtype::Strikeout
                | AnnotationSubtype::Underline
                | AnnotationSubtype::Squiggly
                | AnnotationSubtype::Ink
                | AnnotationSubtype::Stamp
        )
    }

    fn is_border_only(&self) -> bool {
        self.subtype == AnnotationSubtype::Stamp
    }

    /// Mirrors macOS `ReadToolController.cursorForElement` annotation arms.
    fn cursor_icon(&self) -> CursorIcon {
        match self.subtype {
            AnnotationSubtype::Text | AnnotationSubtype::Ink | AnnotationSubtype::Stamp => {
                CursorIcon::Grab
            }
            _ => CursorIcon::Default,
        }
    }

    /// Mirrors macOS `DashedOutlineView.lineColor`.
    fn dash_rgb(&self, dark: bool) -> (u8, u8, u8) {
        let uses_annot_color = matches!(
            self.subtype,
            AnnotationSubtype::Highlight
                | AnnotationSubtype::Strikeout
                | AnnotationSubtype::Underline
                | AnnotationSubtype::Squiggly
                | AnnotationSubtype::Ink
                | AnnotationSubtype::Text
        );
        if uses_annot_color {
            (
                (self.color.0.clamp(0.0, 1.0) * 255.0) as u8,
                (self.color.1.clamp(0.0, 1.0) * 255.0) as u8,
                (self.color.2.clamp(0.0, 1.0) * 255.0) as u8,
            )
        } else if dark {
            (10, 132, 255)
        } else {
            (0, 122, 255)
        }
    }
}

#[derive(Clone, Debug)]
struct SelectionState {
    anchor: Option<PagePoint>,
    head: Option<PagePoint>,
    selection: Option<TextSelection>,
    request_id: u64,
    gesture_id: u64,
    gesture_page: Option<usize>,
    revision: input::HitRevision,
    word: bool,
    releasing: bool,
    committed: bool,
}

impl Default for SelectionState {
    fn default() -> Self {
        Self {
            anchor: None,
            head: None,
            selection: None,
            request_id: 0,
            gesture_id: 0,
            gesture_page: None,
            revision: input::HitRevision::default(),
            word: false,
            releasing: false,
            committed: false,
        }
    }
}

impl SelectionState {
    fn has_activity(&self) -> bool {
        self.anchor.is_some()
            || self.head.is_some()
            || self.selection.is_some()
            || self.releasing
            || self.committed
    }
}

#[derive(Clone, Copy, Debug)]
struct PointerPress {
    pos: Pos2,
    page: usize,
    time: f64,
    button: egui::PointerButton,
    form_hit: bool,
    form_probe: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FormProbeFallback {
    Text,
    PointAnnotation,
    FillSign,
    Eraser,
}

#[derive(Clone, Copy, Debug)]
struct PendingFormProbe {
    page: usize,
    press: Pos2,
    release: Pos2,
    rect: Rect,
    scale: f32,
    press_point: arc_pdf_model::Vec2,
    release_point: arc_pdf_model::Vec2,
    probe_point: arc_pdf_model::Vec2,
    fallback: FormProbeFallback,
}

#[derive(Debug)]
enum SelectionRequest {
    HitDrag {
        token: u64,
        page: PageId,
        start: Option<usize>,
        end: Option<usize>,
        start_rx: oneshot::Receiver<Result<Option<usize>, ActorError>>,
        end_rx: oneshot::Receiver<Result<Option<usize>, ActorError>>,
    },
    ReplayDrag {
        token: u64,
        page: PageId,
        anchor: usize,
        rx: oneshot::Receiver<Result<Option<usize>, ActorError>>,
    },
    Range {
        token: u64,
        rx: oneshot::Receiver<Result<Option<TextSelection>, ActorError>>,
    },
}

fn edit_kind_refreshes_at_submit(kind: EditKind) -> bool {
    matches!(
        kind,
        EditKind::Markup
            | EditKind::Annotation
            | EditKind::FillSign
            | EditKind::UpdateAnnotation
            | EditKind::RemoveAnnotation
            | EditKind::MoveInk
    )
}

fn edit_kind_touches_annotations(kind: EditKind) -> bool {
    matches!(
        kind,
        EditKind::Markup
            | EditKind::Annotation
            | EditKind::FillSign
            | EditKind::FormField
            | EditKind::UpdateAnnotation
            | EditKind::RemoveAnnotation
            | EditKind::MoveInk
            | EditKind::RotatePage
            | EditKind::DeletePage
            | EditKind::MovePage
            | EditKind::InsertBlankPage
            | EditKind::AppendPages
            | EditKind::InsertPages
    )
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
        let page_prefix_height = page_prefix_heights(&info.page_sizes);
        Self {
            info,
            page_prefix_height,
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
            annotations_changed: false,
            links: Vec::new(),
            links_pending: HashMap::new(),
            linked_pages: HashSet::new(),
            crop_offsets: HashMap::new(),
            crop_offset_pending: HashMap::new(),
            document_id: 1,
            annotations_revision: 0,
            hit_index: input::PageHitIndex::default(),
            form_index: input::FormHitIndex::default(),
            text_index_pending: HashMap::new(),
            form_index_pending: HashMap::new(),
            loaded_text_pages: HashSet::new(),
            loaded_form_pages: HashSet::new(),
            pending_hit: None,
            pointer_press: None,
            pending_form_probe: None,
            last_click: None,
            frame_cursor: None,
            floating_rects: Vec::new(),
            page_ids: HashSet::new(),
            cached_element: HoverElement::None,
            cached_element_point: None,
            vector_geometry: HashMap::new(),
            vector_dirty: HashSet::new(),
            annotation_appearances: HashMap::new(),
            appearance_key_seq: 0,
            geometry_pending: HashMap::new(),
            search_hits: Vec::new(),
            focused_search_hit: None,
            selection: SelectionState::default(),
            selection_pending: None,
            hover_token: 0,
            last_hover_point: None,
            hover_pending: None,
            hover_text_hint: None,
            pending_link_click: None,
            current_page: 0,
            last_visible_log: String::new(),
            scroll_offset: 0.0,
            horizontal_scroll_offset: 0.0,
            wheel_zoom: WheelZoomEase::default(),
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
            pending_markup_click: None,
            ink_drag: None,
            markup_tool: crate::workmode_toolbar::MarkupTool::Select,
            markup_color: crate::workmode_toolbar::DEFAULT_MARKUP_COLOR,
            markup_width: 2.0,
            markup_draft: None,
            fillsign_tool: None,
            fillsign_prompt: None,
            work_mode: crate::pdf_toolbar::WorkMode::Read,
            objects: crate::edit_objects::ObjectEditState::default(),
            last_status: None,
            overlays: crate::overlays::OverlayState::default(),
            pending_overlay_action: None,
            pending_edits: PendingEditQueue::new(),
            pending_page_edit_completions: Vec::new(),
            pending_edit_applied: Vec::new(),
            pending_edit_messages: Vec::new(),
            pending_create_text: None,
        }
    }

    pub fn begin_edit_preview(&mut self) -> PreviewToken {
        self.pending_edits.begin_preview()
    }

    pub fn enqueue_edit(&mut self, request: EditRequest) -> EditId {
        self.pending_edits.enqueue(request)
    }

    pub fn poll_pending_edits(&mut self, actor: &PdfiumActor) {
        self.pending_edits.flush(actor);
        let completed = self.pending_edits.poll();
        self.apply_completed_edits(actor, completed);
    }

    pub fn apply_completed_edits(&mut self, actor: &PdfiumActor, completed: Vec<CompletedEdit>) {
        for completion in completed {
            self.apply_edit_completion(actor, &completion);
            if completion.kind.is_page_structure() {
                self.pending_page_edit_completions.push(completion);
            }
        }
    }

    fn apply_edit_completion(&mut self, actor: &PdfiumActor, completion: &CompletedEdit) {
        match &completion.outcome {
            PendingEditOutcome::Changed { impact, generation } => {
                self.pending_edit_applied.push(completion.edit_id);
                self.apply_edit_generation(*generation);
                if impact.affects_annotations() {
                    self.apply_impact_refresh(actor, impact);
                    if !edit_kind_refreshes_at_submit(completion.kind) {
                        self.annotations_changed = true;
                    }
                }
                if matches!(
                    completion.kind,
                    EditKind::CreateImage
                        | EditKind::CreateText
                        | EditKind::SetObjectMatrix
                        | EditKind::RemoveObject
                        | EditKind::ReorderObject
                ) {
                    self.objects.invalidate_loaded();
                    self.pending_edit_messages
                        .push("Object updated".to_owned());
                }
                if let EditValue::Text(_, _) = &completion.value {
                    if let Some((page, point)) = self.pending_create_text.take() {
                        self.pending_text_click = Some((page, point));
                    }
                }
            }
            PendingEditOutcome::Unchanged { generation } => {
                self.apply_edit_generation(*generation);
                if matches!(completion.kind, EditKind::CreateText) {
                    self.pending_create_text = None;
                }
            }
            PendingEditOutcome::Failed { error } => {
                let failure = EditFailure {
                    edit_id: completion.edit_id,
                    kind: completion.kind,
                    error: error.clone(),
                };
                self.pending_edit_messages.push(failure.label());
                if completion.preview_matched {
                    self.rollback_preview(completion.kind);
                }
                if edit_kind_touches_annotations(completion.kind) {
                    self.refresh_hit_data(actor);
                    self.annotations_changed = true;
                }
                if matches!(
                    completion.kind,
                    EditKind::CreateImage
                        | EditKind::CreateText
                        | EditKind::SetObjectMatrix
                        | EditKind::RemoveObject
                        | EditKind::ReorderObject
                ) {
                    self.objects.invalidate_loaded();
                }
                if matches!(completion.kind, EditKind::CreateText) {
                    self.pending_create_text = None;
                }
            }
        }
    }

    fn rollback_preview(&mut self, kind: EditKind) {
        match kind {
            EditKind::Markup | EditKind::Annotation => {
                self.clear_selection();
                self.overlays.dismiss_markup();
                self.overlays.dismiss_annotation();
            }
            EditKind::FillSign => {
                self.fillsign_prompt = None;
            }
            EditKind::MoveInk => {
                self.ink_drag = None;
            }
            _ => {}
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
        self.pending_edits.begin_preview();
        self.pending_edits.enqueue(EditRequest::FillSign(edit));
        self.pending_edits.flush(actor);
    }

    pub fn set_work_mode(&mut self, mode: crate::pdf_toolbar::WorkMode) {
        if self.work_mode != mode {
            self.work_mode = mode;
            self.on_tool_switch();
        }
    }

    pub fn set_fill_sign_tool(&mut self, tool: crate::workmode_toolbar::FillSignTool) {
        use crate::workmode_toolbar::FillSignTool as UiTool;
        let next = match tool {
            UiTool::Selection | UiTool::Hand => None,
            UiTool::Text => Some(arc_pdf_model::FillSignTool::Text),
            UiTool::Date => Some(arc_pdf_model::FillSignTool::Date),
            UiTool::Signature => Some(arc_pdf_model::FillSignTool::Signature),
            UiTool::Check => Some(arc_pdf_model::FillSignTool::Check),
            UiTool::Cross => Some(arc_pdf_model::FillSignTool::Cross),
            UiTool::Stamp => Some(arc_pdf_model::FillSignTool::Stamp),
            UiTool::Image => Some(arc_pdf_model::FillSignTool::Image),
        };
        if self.fillsign_tool != next {
            self.on_tool_switch();
        }
        self.fillsign_tool = next;
        self.fillsign_prompt = None;
    }

    /// Refresh annotation snapshots and invalidate the visible-page link cache.
    /// Links are reloaded on demand only for visible pages (macOS/GPUI
    /// `load_links`): `FPDFLink_LoadWebLinks` loads a page's whole text layer,
    /// so scanning all pages on open caused a multi-GB memory spike.
    fn refresh_hit_data(&mut self, actor: &PdfiumActor) {
        self.annotations_revision = self.annotations_revision.wrapping_add(1);
        self.form_index.clear();
        self.form_index_pending.clear();
        self.loaded_form_pages.clear();
        self.annotations_pending = Some(actor.annotations());
        self.links.clear();
        self.links_pending.clear();
        self.linked_pages.clear();
    }

    pub fn apply_impact_refresh(&mut self, actor: &PdfiumActor, impact: &EditImpact) {
        let pages = match impact.affected_pages() {
            AffectedPages::All => {
                self.refresh_hit_data(actor);
                return;
            }
            AffectedPages::Pages(pages) => pages,
        };
        let page_count = self.page_count();
        if pages.iter().any(|page| page.0 as usize >= page_count) {
            self.refresh_hit_data(actor);
            return;
        }
        match impact.scope() {
            Scope::Comments => self.reload_annotations(actor),
            Scope::Form => {
                self.reload_annotations(actor);
                for page in pages {
                    let page = page.0 as usize;
                    self.form_index.remove_page(page);
                    self.form_index_pending.remove(&page);
                    self.loaded_form_pages.remove(&page);
                }
            }
            Scope::Links => {
                self.reload_annotations(actor);
                for page in pages {
                    let page = page.0 as usize;
                    self.links.retain(|link| link.page.0 as usize != page);
                    self.links_pending.remove(&page);
                    self.linked_pages.remove(&page);
                }
            }
            Scope::Full | Scope::Content | Scope::Metadata => self.refresh_hit_data(actor),
        }
    }

    fn reload_annotations(&mut self, actor: &PdfiumActor) {
        self.annotations_revision = self.annotations_revision.wrapping_add(1);
        self.annotations_pending = Some(actor.annotations());
    }

    fn refresh_annotation_page(&mut self, actor: &PdfiumActor, page: PageId) {
        self.apply_impact_refresh(actor, &EditImpact::page(Scope::Comments, page));
    }

    pub fn refresh_annotations(&mut self, actor: &PdfiumActor) {
        self.refresh_hit_data(actor);
    }

    fn invalidate_annotation_layers(&mut self) {
        self.vector_geometry.clear();
        self.vector_dirty.clear();
        self.annotation_appearances.clear();
        self.geometry_pending.clear();
    }

    fn invalidate_annotation_layer(&mut self, key: (usize, usize)) {
        self.annotation_appearances.remove(&key);
        self.geometry_pending.remove(&key);
        self.vector_dirty.insert(key);
    }

    fn commit_ink_visual_delta(&mut self, page: usize, index: usize, delta: Vec2) {
        self.geometry_pending.remove(&(page, index));
        self.vector_dirty.remove(&(page, index));
        if let Some(VectorGeometry::Ink { strokes, .. }) = self
            .vector_geometry
            .get_mut(&(page, index))
            .map(|entry| &mut entry.geometry)
        {
            for stroke in strokes {
                for point in stroke {
                    point.x += delta.x;
                    point.y -= delta.y;
                }
            }
        }
        if let Some(annot) = self
            .annotations
            .iter_mut()
            .find(|annot| annot.page.0 as usize == page && annot.index == index)
        {
            annot.rect.origin.x += delta.x;
            annot.rect.origin.y += delta.y;
        }
    }

    pub fn set_markup_style(
        &mut self,
        tool: crate::workmode_toolbar::MarkupTool,
        color: (f32, f32, f32),
        width: f32,
    ) {
        if self.markup_tool != tool {
            self.markup_draft = None;
            self.on_tool_switch();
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
        let scale = self.current_scale().max(f32::EPSILON) as f64;
        let gap = (PAGE_GAP_PT + DEFAULT_ITEM_SPACING_Y) as f64;
        let mut y = self.scroll_offset as f64;
        for (page, size) in self.info.page_sizes.iter().enumerate() {
            let height = size.height as f64 * scale;
            if y < height + gap * 0.5 {
                return (page, (y.max(0.0) / scale).min(size.height as f64) as f32);
            }
            y -= height + gap;
        }
        (self.page_count().saturating_sub(1), 0.0)
    }

    pub fn restore_reading_position(&mut self, page: usize, y_offset: f32) {
        self.pending_go_to_page = None;
        self.pending_go_to_offset = None;
        self.pending_restore = Some((page, y_offset));
        self.current_page = page.min(self.page_count().saturating_sub(1));
    }

    pub fn visible_page_texture_at(
        &self,
        point: Pos2,
    ) -> Option<(TextureHandle, Rect)> {
        self.visible_page_rects
            .iter()
            .filter(|(_, rect)| rect.contains(point))
            .find_map(|(page, rect)| {
                self.cache
                    .pages
                    .get(page)
                    .and_then(|entry| entry.handle.clone())
                    .map(|handle| (handle, *rect))
            })
            .or_else(|| {
                self.visible_page_rects
                    .iter()
                    .find_map(|(page, rect)| {
                        self.cache
                            .pages
                            .get(page)
                            .and_then(|entry| entry.handle.clone())
                            .map(|handle| (handle, *rect))
                    })
            })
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
        if self.edit_mode_active != active {
            self.on_tool_switch();
        }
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
        self.wheel_zoom.stop();
        crate::logger::layout_log(format_args!(
            "zoom_mode {:?} -> {mode:?} scroll={:.2}",
            self.zoom_mode, self.scroll_offset
        ));
        self.zoom_mode = mode;
    }

    pub fn zoom_in(&mut self) {
        self.wheel_zoom.stop();
        self.set_absolute_scale((self.current_scale() * 1.25).clamp(MIN_SCALE, MAX_SCALE));
    }

    pub fn zoom_out(&mut self) {
        self.wheel_zoom.stop();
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
        crate::logger::layout_log(format_args!(
            "set_absolute_scale {:.5} (was {:?} {:.5}) scroll={:.2}",
            scale, self.zoom_mode, self.zoom, self.scroll_offset
        ));
        self.zoom_mode = ZoomMode::Absolute;
        self.zoom = scale;
        // Scale changes are handled by PageTextureCache::ensure_page via
        // `entry.scale`/`handle_scale`; do not bump content generation here or
        // every zoom frame cancels all in-flight page renders.
    }

    fn invalidate_generation(&mut self) {
        self.generation += 1;
        self.cache.invalidate_generation(self.generation);
    }

    pub fn apply_edit_generation(&mut self, generation: u64) {
        if generation != self.content_generation {
            self.content_generation = generation;
            self.invalidate_generation();
            self.invalidate_hit_caches();
            self.cancel_pending_pointer_gesture();
            if self.selection.has_activity() {
                self.clear_selection();
            }
        }
    }

    fn hit_revision(&self) -> input::HitRevision {
        input::HitRevision {
            document: self.document_id,
            content: self.content_generation,
            annotations: self.annotations_revision,
        }
    }

    fn invalidate_hit_caches(&mut self) {
        self.hit_index.clear();
        self.form_index.clear();
        self.text_index_pending.clear();
        self.form_index_pending.clear();
        self.loaded_text_pages.clear();
        self.loaded_form_pages.clear();
        self.last_hover_point = None;
        self.hover_text_hint = None;
        self.hover_token = self.hover_token.wrapping_add(1);
        self.hover_pending = None;
        self.pending_form_probe = None;
    }

    fn cancel_pending_pointer_gesture(&mut self) {
        if let Some(mut pending) = self.pending_hit.take() {
            pending.pending.gesture.cancel();
        }
        self.selection_pending = None;
        self.pending_link_click = None;
        self.pending_form_probe = None;
    }

    fn on_tool_switch(&mut self) {
        if let Some(pending) = self.pending_hit.as_mut() {
            pending.pending.gesture.on_tool_switch();
        }
        self.pending_hit = None;
        self.selection_pending = None;
        if self.selection.has_activity() {
            self.clear_selection();
        }
        self.pointer_press = None;
        self.pending_link_click = None;
        self.pending_form_probe = None;
        self.clear_hover_state();
    }

    pub fn on_document_switched(&mut self) {
        self.document_id = self.document_id.wrapping_add(1);
        self.invalidate_hit_caches();
        self.cancel_pending_pointer_gesture();
        self.pointer_press = None;
        self.last_click = None;
        self.pending_link_click = None;
        if self.selection.has_activity() {
            self.clear_selection();
        }
        self.clear_hover_state();
    }

    pub fn reload_document(&mut self, info: DocumentInfo, actor: &PdfiumActor) {
        self.wheel_zoom.stop();
        self.document_id = self.document_id.wrapping_add(1);
        self.annotations_revision = self.annotations_revision.wrapping_add(1);
        self.content_generation = info.generation.0;
        self.generation = info.generation.0;
        self.cache.invalidate_generation(self.generation);
        self.page_prefix_height = page_prefix_heights(&info.page_sizes);
        self.info = info;
        self.current_page = self.current_page.min(self.page_count().saturating_sub(1));
        self.annotations.clear();
        self.links.clear();
        self.linked_pages.clear();
        self.links_pending.clear();
        self.crop_offsets.clear();
        self.crop_offset_pending.clear();
        self.invalidate_hit_caches();
        self.cancel_pending_pointer_gesture();
        self.pointer_press = None;
        self.last_click = None;
        self.pending_link_click = None;
        self.refresh_hit_data(actor);
        self.invalidate_annotation_layers();
        self.search_hits.clear();
        self.focused_search_hit = None;
        self.clear_selection();
        self.clear_hover_state();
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

    fn update_scale(&mut self, scale: f32) {
        if !self.initialized {
            self.initialized = true;
            if self.zoom_mode != ZoomMode::Absolute {
                self.zoom = scale;
            }
        }
        // `last_scale` is the exact layout scale of the previous frame: the
        // zoom anchor compensation must use the same scale the page rects were
        // laid out with. Throttling it (as the log inside `show` does) leaves
        // `current_scale()` stale during eased zoom, so each frame pairs an
        // outdated scale with the current scroll offset and the anchor drifts.
        self.last_scale = scale;
    }

    fn content_height(&self, scale: f32, gap: f32) -> f32 {
        let total = *self.page_prefix_height.last().unwrap_or(&0.0);
        (total * scale as f64 + self.page_count() as f64 * gap as f64) as f32
    }

    fn max_page_width(&self) -> f32 {
        self.info
            .page_sizes
            .iter()
            .map(|size| size.width)
            .fold(0.0_f32, f32::max)
    }

    fn anchored_scroll_offset(
        &self,
        old_scroll: f32,
        anchor_y_local: f32,
        old_scale: f32,
        new_scale: f32,
        gap: f32,
    ) -> f32 {
        anchored_scroll_offset(
            &self.info.page_sizes,
            old_scroll,
            anchor_y_local,
            old_scale,
            new_scale,
            gap,
        )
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
        self.pending_hit = None;
        self.selection.request_id
    }

    pub fn clear_selection(&mut self) {
        let request_id = self.next_selection_token();
        let gesture_id = self.selection.gesture_id.wrapping_add(1);
        self.selection = SelectionState {
            request_id,
            gesture_id,
            revision: self.hit_revision(),
            ..Default::default()
        };
        self.overlays.dismiss_markup();
        crate::logger::selection_log(format_args!("clear token={request_id}"));
    }

    pub fn cancel_gesture(&mut self) -> bool {
        let mut cancelled = false;
        if self.ink_drag.take().is_some() {
            cancelled = true;
        }
        if self.pending_markup_click.take().is_some() {
            cancelled = true;
        }
        if self.markup_draft.take().is_some() {
            cancelled = true;
        }
        if self.fillsign_prompt.take().is_some() {
            cancelled = true;
        }
        if self.objects.cancel_interaction() {
            cancelled = true;
        }
        if let Some(mut pending) = self.pending_hit.take() {
            pending.pending.gesture.cancel();
            cancelled = true;
        }
        if self.selection.has_activity()
            || self.selection_pending.is_some()
        {
            self.clear_selection();
            cancelled = true;
        }
        self.pointer_press = None;
        if self.overlays.dismiss_transient() {
            cancelled = true;
        }
        cancelled
    }

    fn begin_selection(
        &mut self,
        actor: &PdfiumActor,
        at: PagePoint,
        word: bool,
        press_screen: Pos2,
        page_rect: Rect,
    ) {
        self.pending_edits.begin_preview();
        let token = self.next_selection_token();
        let gesture_id = self.selection.gesture_id.wrapping_add(1);
        let revision = self.hit_revision();
        crate::logger::selection_log(format_args!(
            "begin anchor=({:.2},{:.2})@page{} press=({:.2},{:.2}) word={} token={} gesture={}",
            at.x, at.y, at.page, press_screen.x, press_screen.y, word, token, gesture_id
        ));
        self.selection = SelectionState {
            anchor: Some(at),
            head: Some(at),
            request_id: token,
            gesture_id,
            gesture_page: Some(at.page),
            revision,
            word,
            ..Default::default()
        };
        self.overlays.dismiss_markup();
        self.overlays.dismiss_annotation();
        let page = PageId(at.page as u32);
        let rx = actor.hit_test_text(page, arc_pdf_model::Vec2::new(at.x, at.y));
        let gesture = input::DeferredReplay::new(
            at.page,
            press_screen,
            arc_pdf_model::Vec2::new(at.x, at.y),
            page_rect,
            word,
        );
        let hit_token = input::HitToken::new(gesture_id, token, at.page, revision);
        self.pending_hit = Some(input::PendingHit::new(hit_token, gesture, rx));
        crate::logger::selection_log(format_args!(
            "hit_point page={} point=({:.2},{:.2}) word={} token={}",
            at.page, at.x, at.y, word, token
        ));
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
        if let Some(pending) = self.pending_hit.as_mut() {
            if !pending.pending.gesture.released_before_hit() {
                let press = pending.pending.gesture.press;
                let press_page = pending.pending.gesture.press_page;
                pending
                    .pending
                    .gesture
                    .on_release(press, Some(press_page), true);
            }
        }
        crate::logger::selection_log(format_args!(
            "finish pending_hit={} pending_request={} releasing_will_wait={}",
            self.pending_hit.is_some(),
            self.selection_pending.is_some(),
            self.selection.releasing
        ));
        if self.pending_hit.is_some() || self.selection_pending.is_some() {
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
        if let Some(subtype) = self.markup_subtype() {
            let page = selection.page;
            let edit = arc_pdf_worker::MarkupEdit {
                page,
                style: arc_pdf_model::MarkupStyle {
                    subtype,
                    color: self.markup_color,
                },
                quads: selection.rects,
            };
            self.pending_edits.enqueue(EditRequest::Markup(edit));
            self.pending_edits.flush(actor);
            self.annotations_changed = true;
            self.refresh_annotation_page(actor, page);
            self.clear_selection();
            self.overlays.dismiss_annotation();
        } else if !selection.rects.is_empty() {
            let min_x = selection
                .rects
                .iter()
                .map(|rect| rect.origin.x)
                .fold(f32::INFINITY, f32::min);
            let min_y = selection
                .rects
                .iter()
                .map(|rect| rect.origin.y)
                .fold(f32::INFINITY, f32::min);
            let max_x = selection
                .rects
                .iter()
                .map(|rect| rect.origin.x + rect.size.width)
                .fold(f32::NEG_INFINITY, f32::max);
            let max_y = selection
                .rects
                .iter()
                .map(|rect| rect.origin.y + rect.size.height)
                .fold(f32::NEG_INFINITY, f32::max);
            let bounds = Rect::from_min_max(Pos2::new(min_x, min_y), Pos2::new(max_x, max_y));
            crate::logger::selection_log(format_args!(
                "panel page={} page_bounds={:?} quads={}",
                selection.page.0, bounds, selection.rects.len()
            ));
            self.overlays.open_markup(
                bounds,
                selection.page.0 as usize,
                selection.rects.clone(),
                selection.text.clone(),
                self.markup_color,
            );
        }
        ctx.request_repaint();
    }

    fn apply_selection(&mut self, actor: &PdfiumActor, ctx: &Context, selection: TextSelection, token: u64) {
        if token != self.selection.request_id
            || self.selection.committed
            || !self.selection.revision.matches(&self.hit_revision())
        {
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

    fn apply_replay_plan(
        &mut self,
        actor: &PdfiumActor,
        ctx: &Context,
        plan: input::ReplayPlan,
    ) {
        match plan {
            input::ReplayPlan::Discard => {}
            input::ReplayPlan::Finish => {
                self.selection_pending = None;
                self.commit_selection(actor, ctx);
            }
            input::ReplayPlan::ApplyAnchor { page, char_index } => {
                let token = self.selection.request_id;
                let word = self.selection.word;
                crate::logger::selection_log(format_args!(
                    "replay anchor page={page} index={char_index} token={token}"
                ));
                let range_rx = actor.select_text(
                    PageId(page as u32),
                    char_index,
                    char_index,
                    token,
                    word,
                );
                self.selection_pending = Some(SelectionRequest::Range { token, rx: range_rx });
                ctx.request_repaint_after(Duration::from_millis(16));
            }
            input::ReplayPlan::Click {
                page,
                char_index,
                word,
            } => {
                let token = self.selection.request_id;
                crate::logger::selection_log(format_args!(
                    "replay click page={page} index={char_index} word={word} token={token}"
                ));
                let range_rx = actor.select_text(
                    PageId(page as u32),
                    char_index,
                    char_index,
                    token,
                    word,
                );
                self.selection_pending = Some(SelectionRequest::Range { token, rx: range_rx });
                ctx.request_repaint_after(Duration::from_millis(16));
            }
            input::ReplayPlan::Drag {
                page,
                anchor_index,
                head,
            } => {
                let token = self.next_selection_token();
                crate::logger::selection_log(format_args!(
                    "replay drag page={page} anchor={anchor_index} head=({:.2},{:.2}) token={token}",
                    head.x, head.y
                ));
                let head_rx = actor.hit_test_text(PageId(page as u32), head);
                self.selection_pending = Some(SelectionRequest::ReplayDrag {
                    token,
                    page: PageId(page as u32),
                    anchor: anchor_index,
                    rx: head_rx,
                });
                ctx.request_repaint_after(Duration::from_millis(16));
            }
        }
    }

    fn poll_selection(&mut self, actor: &PdfiumActor, ctx: &Context) {
        if (self.selection.has_activity() || self.pending_hit.is_some() || self.selection_pending.is_some())
            && !self.selection.revision.matches(&self.hit_revision())
        {
            crate::logger::selection_log(format_args!("discard stale selection revision"));
            self.pending_hit = None;
            self.selection_pending = None;
            self.clear_selection();
            return;
        }
        if let Some(mut pending) = self.pending_hit.take() {
            let current = input::HitToken::new(
                self.selection.gesture_id,
                self.selection.request_id,
                self.selection
                    .gesture_page
                    .unwrap_or(pending.pending.token.page),
                self.selection.revision,
            );
            match pending.rx.try_recv() {
                Ok(Some(Ok(hit))) => {
                    if !pending.pending.is_current(&current)
                        || !pending
                            .pending
                            .token
                            .revision
                            .matches(&self.hit_revision())
                    {
                        crate::logger::selection_log(format_args!(
                            "hit_point_stale token={:?} current={:?}",
                            pending.pending.token, current
                        ));
                    } else {
                        crate::logger::selection_log(format_args!(
                            "hit_point_result hit={hit:?} gesture={} token={}",
                            pending.pending.token.gesture_id,
                            pending.pending.token.request_id
                        ));
                        let plan = pending.pending.replay_plan(hit);
                        self.apply_replay_plan(actor, ctx, plan);
                    }
                }
                Ok(None) => {
                    self.pending_hit = Some(pending);
                    ctx.request_repaint_after(Duration::from_millis(16));
                }
                Ok(Some(Err(error))) => {
                    log::debug!("selection hit test failed: {error}");
                    if self.selection.releasing {
                        self.selection_pending = None;
                        self.commit_selection(actor, ctx);
                    }
                }
                Err(_) => {}
            }
        }
        let Some(request) = self.selection_pending.take() else {
            return;
        };
        match request {
            SelectionRequest::HitDrag {
                token,
                page,
                mut start,
                mut end,
                mut start_rx,
                mut end_rx,
            } => {
                if token != self.selection.request_id {
                    return;
                }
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
                    if start != usize::MAX && end != usize::MAX && start != end {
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
            SelectionRequest::ReplayDrag {
                token,
                page,
                anchor,
                mut rx,
            } => {
                if token != self.selection.request_id {
                    return;
                }
                match rx.try_recv() {
                    Ok(Some(Ok(index))) => {
                        let (start, end) = match index {
                            Some(index) => (anchor.min(index), anchor.max(index)),
                            None => (anchor, anchor),
                        };
                        crate::logger::selection_log(format_args!(
                            "replay_drag_result anchor={} end={:?} token={}",
                            anchor, index, token
                        ));
                        let range_rx = actor.select_text(page, start, end, token, false);
                        self.selection_pending = Some(SelectionRequest::Range { token, rx: range_rx });
                        ctx.request_repaint_after(Duration::from_millis(16));
                    }
                    Ok(None) => {
                        self.selection_pending = Some(SelectionRequest::ReplayDrag {
                            token,
                            page,
                            anchor,
                            rx,
                        });
                        ctx.request_repaint_after(Duration::from_millis(16));
                    }
                    Ok(Some(Err(error))) => {
                        log::debug!("selection replay drag hit failed: {error}");
                        if self.selection.releasing {
                            self.selection_pending = None;
                            self.commit_selection(actor, ctx);
                        }
                    }
                    Err(_) => {}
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

    /// Load links and crop-box offsets for visible pages only, matching
    /// macOS/GPUI `load_links` (never scan the whole document on open).
    fn request_visible_metadata(&mut self, actor: &PdfiumActor, visible: &HashSet<usize>) {
        for &page in visible {
            if !self.linked_pages.contains(&page) && !self.links_pending.contains_key(&page) {
                self.links_pending
                    .insert(page, actor.links(vec![PageId(page as u32)]));
            }
            if !self.crop_offsets.contains_key(&page)
                && !self.crop_offset_pending.contains_key(&page)
            {
                self.crop_offset_pending
                    .insert(page, actor.crop_box_offset(PageId(page as u32)));
            }
            if !self.loaded_text_pages.contains(&page)
                && !self.text_index_pending.contains_key(&page)
            {
                self.text_index_pending
                    .insert(page, actor.extract_text(PageId(page as u32)));
            }
            if !self.loaded_form_pages.contains(&page)
                && !self.form_index_pending.contains_key(&page)
            {
                self.form_index_pending
                    .insert(page, actor.form_widgets(PageId(page as u32)));
            }
        }
    }

    fn poll_hit_indexes(&mut self, ctx: &Context) {
        let mut text_pending = std::mem::take(&mut self.text_index_pending);
        let mut remaining_text = HashMap::new();
        for (page, mut receiver) in text_pending.drain() {
            match receiver.try_recv() {
                Ok(Some(Ok(model))) => {
                    let height = self.page_unrotated_size(page).y;
                    let rotation = self
                        .info
                        .page_rotations
                        .get(page)
                        .copied()
                        .unwrap_or(0) as i32;
                    self.hit_index.set_page(page, &model, height, rotation);
                    self.loaded_text_pages.insert(page);
                    ctx.request_repaint();
                }
                Ok(Some(Err(error))) => {
                    log::debug!("text index unavailable for page {page}: {error}");
                }
                Ok(None) => {
                    remaining_text.insert(page, receiver);
                }
                Err(_) => {}
            }
        }
        self.text_index_pending = remaining_text;
        let mut form_pending = std::mem::take(&mut self.form_index_pending);
        let mut remaining_forms = HashMap::new();
        for (page, mut receiver) in form_pending.drain() {
            match receiver.try_recv() {
                Ok(Some(Ok(widgets))) => {
                    let candidates = widgets
                        .into_iter()
                        .map(|widget| input::FormWidgetCandidate {
                            page,
                            rect: widget.rect,
                            name: widget.name,
                            field_type: widget.field_type,
                            flags: widget.flags,
                            value: widget.value,
                        })
                        .collect();
                    self.form_index.set_page(page, candidates);
                    self.loaded_form_pages.insert(page);
                    ctx.request_repaint();
                }
                Ok(Some(Err(error))) => {
                    log::debug!("form index unavailable for page {page}: {error}");
                    self.form_index.mark_unavailable(page);
                    self.loaded_form_pages.insert(page);
                    ctx.request_repaint();
                }
                Ok(None) => {
                    remaining_forms.insert(page, receiver);
                }
                Err(_) => {
                    self.form_index.mark_unavailable(page);
                    self.loaded_form_pages.insert(page);
                }
            }
        }
        self.form_index_pending = remaining_forms;
    }

    fn page_rotation(&self, page: usize) -> input::PageRotation {
        input::PageRotation::from_pdfium(
            self.info.page_rotations.get(page).copied().unwrap_or(0) as i32,
        )
    }

    fn page_transform(
        &self,
        page: usize,
        page_rect: Rect,
        scale: f32,
    ) -> input::PageTransform {
        let size = self
            .info
            .page_sizes
            .get(page)
            .copied()
            .unwrap_or(arc_pdf_model::Size::new(612.0, 792.0));
        input::PageTransform::new(
            page_rect,
            Vec2::new(size.width, size.height),
            scale,
            self.crop_offset(page),
            self.page_rotation(page),
        )
    }

    fn page_unrotated_size(&self, page: usize) -> Vec2 {
        let size = self
            .info
            .page_sizes
            .get(page)
            .copied()
            .unwrap_or(arc_pdf_model::Size::new(612.0, 792.0));
        if self.page_rotation(page).swaps_axes() {
            Vec2::new(size.height, size.width)
        } else {
            Vec2::new(size.width, size.height)
        }
    }

    fn page_tool(&self) -> input::PageTool {
        use crate::pdf_toolbar::WorkMode;
        use crate::workmode_toolbar::MarkupTool as Tool;
        if self.edit_mode_active {
            return input::PageTool::Edit;
        }
        match self.work_mode {
            WorkMode::Read => input::PageTool::Read,
            WorkMode::Markup => match self.markup_tool {
                Tool::Select => input::PageTool::MarkupSelect,
                Tool::Hand => input::PageTool::Hand,
                Tool::Highlight | Tool::Strikeout | Tool::Underline | Tool::Squiggly => {
                    input::PageTool::MarkupText
                }
                Tool::Pen
                | Tool::Highlighter
                | Tool::Note
                | Tool::Rectangle
                | Tool::Circle
                | Tool::Line
                | Tool::Arrow
                | Tool::Emoji => {
                    if matches!(self.markup_tool, Tool::Note | Tool::Emoji) {
                        input::PageTool::MarkupPoint
                    } else {
                        input::PageTool::MarkupDraw
                    }
                }
                Tool::Eraser => input::PageTool::Eraser,
            },
            WorkMode::FillSign => {
                if self.fillsign_tool.is_some() {
                    input::PageTool::FillSign
                } else {
                    input::PageTool::MarkupSelect
                }
            }
            _ => input::PageTool::MarkupSelect,
        }
    }

    fn page_router(
        &self,
        page: usize,
        page_rect: Rect,
        scale: f32,
    ) -> input::PageRouter {
        let transform = self.page_transform(page, page_rect, scale);
        let unrotated = transform.unrotated_size();
        let mut router = input::PageRouter::new();
        let page_links: Vec<&LinkSnapshot> = self
            .links
            .iter()
            .filter(|link| link.page.0 as usize == page)
            .collect();
        for (i, link) in page_links.iter().enumerate() {
            let top_left = pdf_rect_to_top_left(link.rect, unrotated.y);
            let screen = transform.unrotated_rect_to_screen(model_rect_to_egui(top_left));
            let order = page_links.len().saturating_sub(1 + i) as u32;
            router.add(
                input::Hit::rect(
                    page,
                    input::Layer::Link,
                    order,
                    input::Owner::Link {
                        page,
                        target: link.target.clone(),
                    },
                    screen,
                )
                .with_cursor(CursorIcon::PointingHand),
            );
        }
        let page_annotations: Vec<&AnnotationSnapshot> = self
            .annotations
            .iter()
            .filter(|annot| annot.page.0 as usize == page)
            .collect();
        for (i, annot) in page_annotations.iter().enumerate() {
            let owner = input::Owner::Annotation {
                page,
                index: annot.index,
                subtype: annot.subtype,
            };
            let cursor = match annot.subtype {
                AnnotationSubtype::Text | AnnotationSubtype::Ink | AnnotationSubtype::Stamp => {
                    CursorIcon::Grab
                }
                AnnotationSubtype::Link => CursorIcon::PointingHand,
                _ => CursorIcon::Default,
            };
            let hit = if annot.quads.is_empty() {
                input::Hit::rect(
                    page,
                    input::Layer::Annotation,
                    i as u32,
                    owner,
                    transform.unrotated_rect_to_screen(model_rect_to_egui(annot.rect)),
                )
            } else {
                let rects: Vec<Rect> = annot
                    .quads
                    .iter()
                    .map(|quad| {
                        let xs = [quad[0], quad[2], quad[4], quad[6]];
                        let ys = [quad[1], quad[3], quad[5], quad[7]];
                        let min_x = xs.iter().copied().fold(f32::INFINITY, f32::min);
                        let max_x = xs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                        let min_y = ys.iter().copied().fold(f32::INFINITY, f32::min);
                        let max_y = ys.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                        let top_left = pdf_rect_to_top_left(
                            arc_pdf_model::Rect::new(
                                min_x,
                                min_y,
                                max_x - min_x,
                                max_y - min_y,
                            ),
                            unrotated.y,
                        );
                        transform.unrotated_rect_to_screen(model_rect_to_egui(top_left))
                    })
                    .collect();
                input::Hit::rect(page, input::Layer::Annotation, i as u32, owner, Rect::NOTHING)
                    .with_rects(rects)
            };
            router.add(
                hit.with_cursor(cursor)
                    .with_draggable(annot.subtype == AnnotationSubtype::Ink),
            );
        }
        for (i, candidate) in self.form_index.candidates(page).iter().enumerate() {
            let screen = transform.unrotated_rect_to_screen(model_rect_to_egui(candidate.rect));
            router.add(input::Hit::rect(
                page,
                input::Layer::Form,
                i as u32,
                input::Owner::Form {
                    page,
                    field_name: candidate.name.clone(),
                    field_type: candidate.field_type,
                    read_only: candidate.read_only(),
                },
                screen,
            ));
        }
        if let Some(index) = self.hit_index.page(page) {
            if index.usable {
                for character in &index.characters {
                    if character.is_break {
                        continue;
                    }
                    let screen = transform.unrotated_rect_to_screen(model_rect_to_egui(character.rect));
                    router.add(
                        input::Hit::rect(
                            page,
                            input::Layer::Text,
                            character.index as u32,
                            input::Owner::Text {
                                page,
                                char_index: Some(character.index),
                            },
                            screen,
                        )
                        .with_cursor(CursorIcon::Text),
                    );
                }
            }
        }
        router
    }

    fn poll_visible_metadata(&mut self, ctx: &Context) {
        let mut completed_links = Vec::new();
        for (page, receiver) in &mut self.links_pending {
            match receiver.try_recv() {
                Ok(Some(Ok(links))) => {
                    self.links.retain(|link| link.page.0 as usize != *page);
                    self.links.extend(links);
                    self.linked_pages.insert(*page);
                    completed_links.push(*page);
                    ctx.request_repaint();
                }
                Ok(Some(Err(error))) => {
                    log::debug!("link list unavailable for page {page}: {error}");
                    completed_links.push(*page);
                }
                Ok(None) => {}
                Err(_) => completed_links.push(*page),
            }
        }
        for page in completed_links {
            self.links_pending.remove(&page);
        }

        let mut completed_crop = Vec::new();
        for (page, receiver) in &mut self.crop_offset_pending {
            match receiver.try_recv() {
                Ok(Some(Ok(offset))) => {
                    if self.crop_offsets.get(page) != Some(&offset) {
                        self.crop_offsets.insert(*page, offset);
                        ctx.request_repaint();
                    }
                    completed_crop.push(*page);
                }
                Ok(Some(Err(error))) => {
                    log::debug!("crop box offset unavailable for page {page}: {error}");
                    completed_crop.push(*page);
                }
                Ok(None) => {}
                Err(_) => completed_crop.push(*page),
            }
        }
        for page in completed_crop {
            self.crop_offset_pending.remove(&page);
        }
    }

    fn crop_offset(&self, page: usize) -> (f32, f32) {
        self.crop_offsets.get(&page).copied().unwrap_or((0.0, 0.0))
    }

    /// Effective page rect in screen space after subtracting `cropBoxOffset`
    /// (macOS `Page.cropBoxOffset.reverse()`), used for all PDF↔screen maps.
    fn view_page_rect(&self, page_rect: Rect, page: usize, scale: f32) -> Rect {
        crop_shifted_rect(page_rect, self.crop_offset(page), scale)
    }

    fn poll_hover_cursor(&mut self, ctx: &Context) {
        if let Some((token, revision, mut rx)) = self.hover_pending.take() {
            match rx.try_recv() {
                Ok(Some(Ok(hit))) => {
                    if token == self.hover_token && revision.matches(&self.hit_revision()) {
                        self.hover_text_hint = Some(hit.is_some());
                        if let Some((page, point)) = self.cached_element_point {
                            if self.hit_index.page(page).is_some_and(|index| index.usable) {
                                let _ = self.hit_index.compare_with_actor(
                                    page,
                                    point,
                                    input::TEXT_HIT_TOLERANCE,
                                    hit,
                                );
                            }
                        }
                        let element = self.resolve_cached_element(hit.is_some());
                        if element != self.cached_element {
                            self.cached_element = element;
                            ctx.request_repaint();
                        }
                    }
                }
                Ok(None) => {
                    self.hover_pending = Some((token, revision, rx));
                    ctx.request_repaint_after(Duration::from_millis(16));
                }
                Ok(Some(Err(error))) => log::debug!("hover text hit test failed: {error}"),
                Err(_) => {}
            }
        }
    }

    fn clear_hover_state(&mut self) {
        self.last_hover_point = None;
        self.cached_element = HoverElement::None;
        self.cached_element_point = None;
        self.hover_text_hint = None;
        self.hover_token = self.hover_token.wrapping_add(1);
        self.hover_pending = None;
    }

    /// Links take priority over annotations and text (macOS `ElementDetector`).
    fn link_at(&self, page: usize, point: arc_pdf_model::Vec2) -> bool {
        self.link_target_at(page, point).is_some()
            || self.annotations.iter().any(|annot| {
                annot.page.0 as usize == page
                    && annot.subtype == AnnotationSubtype::Link
                    && contains_page_point(annot.rect, point)
            })
    }

    /// Resolved link target at a top-left page point, used by click navigation.
    fn link_target_at(&self, page: usize, point: arc_pdf_model::Vec2) -> Option<arc_pdfium::LinkTarget> {
        let height = self.info.page_sizes.get(page)?.height;
        self.links
            .iter()
            .find(|link| {
                link.page.0 as usize == page
                    && contains_page_point(pdf_rect_to_top_left(link.rect, height), point)
            })
            .map(|link| link.target.clone())
    }

    fn read_annotation_at(&self, page: usize, point: arc_pdf_model::Vec2) -> Option<ReadHover> {
        let height = self.info.page_sizes.get(page)?.height;
        self.annotations
            .iter()
            .rev() // topmost annotation wins
            .find(|annot| annot.page.0 as usize == page && annotation_hits(annot, height, point))
            .map(|annot| ReadHover {
                page,
                index: annot.index,
                subtype: annot.subtype,
                rect: annot.rect,
                quads: annot.quads.clone(),
                contents: annot.contents.trim().to_owned(),
                color: annot.color,
            })
    }

    fn annotation_at(
        &self,
        page: usize,
        pos: Pos2,
        rect: Rect,
        scale: f32,
    ) -> Option<(usize, &AnnotationSnapshot)> {
        let height = self.info.page_sizes.get(page)?.height;
        let point = screen_to_page_point(pos, self.view_page_rect(rect, page, scale), scale);
        self.annotations
            .iter()
            .enumerate()
            .rev()
            .find(|(_, annot)| annot.page.0 as usize == page && annotation_hits(annot, height, point))
            .map(|(i, annot)| (i, annot))
    }

    fn select_annotation(&mut self, page: usize, index: usize) {
        self.pending_edits.begin_preview();
        let Some(annot) = self
            .annotations
            .iter()
            .find(|annot| annot.page.0 as usize == page && annot.index == index)
        else {
            return;
        };
        let style = annotation_panel_style(annot.subtype);
        let contents = annot.contents.clone();
        let color = annot.color;
        self.overlays.open_annotation(
            page,
            index,
            style,
            contents,
            Color32::from_rgb(
                (color.0.clamp(0.0, 1.0) * 255.0).round() as u8,
                (color.1.clamp(0.0, 1.0) * 255.0).round() as u8,
                (color.2.clamp(0.0, 1.0) * 255.0).round() as u8,
            ),
        );
    }

    /// Mirrors macOS `ElementDetector.element(at:)`:
    /// web links / link annotations → annotation outlines → text.
    fn resolve_cached_element(&self, text_hit: bool) -> HoverElement {
        if let Some((page, point)) = self.cached_element_point {
            if self.link_at(page, point) {
                return HoverElement::Link;
            }
            if let Some(hover) = self.read_annotation_at(page, point) {
                return if hover.subtype == AnnotationSubtype::Link {
                    HoverElement::Link
                } else {
                    HoverElement::Annotation(hover)
                };
            }
        }
        if text_hit {
            HoverElement::Text
        } else {
            HoverElement::None
        }
    }

    fn update_hover_cursor(&mut self, actor: &PdfiumActor, page: usize, point: arc_pdf_model::Vec2) {
        let cell = (
            page,
            (point.x / 8.0).floor() as i32,
            (point.y / 8.0).floor() as i32,
        );
        if self.last_hover_point == Some(cell) {
            return;
        }
        self.last_hover_point = Some(cell);
        self.cached_element_point = Some((page, point));
        // Links and annotations resolve synchronously from cached snapshots so
        // the hand cursor and hover card react on the first move; text goes to
        // the pdfium actor (macOS `document.perform` / `getCharIndex`).
        // Keep the previous `cached_element` while a text hit test is pending:
        // resetting it to `None` on every cell makes the IBeam flash back to
        // the arrow until the worker replies (and invalidates the in-flight
        // request on every move, so the text cursor never settles).
        let sync = self.resolve_cached_element(false);
        if !matches!(sync, HoverElement::None) {
            self.cached_element = sync;
        } else if !matches!(self.cached_element, HoverElement::Text) {
            self.cached_element = HoverElement::None;
        }
        if let input::TextIndexOutcome::Candidate(_) =
            self.hit_index
                .candidate_at(page, point, input::TEXT_HIT_TOLERANCE)
        {
            self.hover_text_hint = Some(true);
        }

        let token = self.hover_token.wrapping_add(1);
        self.hover_token = token;
        self.hover_pending = Some((
            token,
            self.hit_revision(),
            actor.hit_test_text(PageId(page as u32), point),
        ));
    }

    /// Mirrors macOS `ReadToolController.cursorForElement`.
    fn hover_cursor_icon(&self) -> CursorIcon {
        match &self.cached_element {
            HoverElement::Link => CursorIcon::PointingHand,
            HoverElement::Text => CursorIcon::Text,
            HoverElement::Annotation(hover) => hover.cursor_icon(),
            HoverElement::None => CursorIcon::Default,
        }
    }

    /// Whether read-mode hover detection (links, annotations, text) is active.
    fn read_hover_active(&self) -> bool {
        !self.edit_mode_active
            && (self.work_mode == crate::pdf_toolbar::WorkMode::Read
                || (self.work_mode == crate::pdf_toolbar::WorkMode::Markup
                    && self.markup_tool == crate::workmode_toolbar::MarkupTool::Select))
    }

    fn tool_cursor_icon(&self) -> Option<CursorIcon> {
        if self.work_mode != crate::pdf_toolbar::WorkMode::Markup {
            return None;
        }
        use crate::workmode_toolbar::MarkupTool as Tool;
        match self.markup_tool {
            Tool::Hand => Some(CursorIcon::Grab),
            Tool::Highlight | Tool::Strikeout | Tool::Underline | Tool::Squiggly => {
                Some(CursorIcon::Text)
            }
            Tool::Pen
            | Tool::Highlighter
            | Tool::Note
            | Tool::Rectangle
            | Tool::Circle
            | Tool::Line
            | Tool::Arrow
            | Tool::Eraser
            | Tool::Emoji => Some(CursorIcon::Crosshair),
            Tool::Select => None,
        }
    }

    fn poll_annotations(&mut self, actor: &PdfiumActor, ctx: &Context) {
        if let Some(mut receiver) = self.annotations_pending.take() {
            match receiver.try_recv() {
                Ok(Some(Ok(annotations))) => {
                    for key in changed_annotation_keys(&self.annotations, &annotations) {
                        self.invalidate_annotation_layer(key);
                    }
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
        // Ink uses a native vector StrokeLayer; shapes use native vector layers.
        let vector_keys: Vec<(usize, usize)> = self
            .annotations
            .iter()
            .filter(|annotation| {
                matches!(
                    annotation.subtype,
                    AnnotationSubtype::Ink
                        | AnnotationSubtype::Square
                        | AnnotationSubtype::Circle
                        | AnnotationSubtype::Line
                )
            })
            .map(|annotation| (annotation.page.0 as usize, annotation.index))
            .collect();
        for key in vector_keys {
            if self.geometry_pending.contains_key(&key)
                || (!self.vector_dirty.contains(&key) && self.vector_geometry.contains_key(&key))
            {
                continue;
            }
            self.vector_dirty.insert(key);
            let receiver = actor.annotation_geometry(PageId(key.0 as u32), key.1);
            self.geometry_pending.insert(key, receiver);
        }
        let mut completed = Vec::new();
        for (key, receiver) in &mut self.geometry_pending {
            match receiver.try_recv() {
                Ok(Some(Ok(Some(geometry)))) => {
                    self.vector_geometry.insert(*key, geometry);
                    self.vector_dirty.remove(key);
                    completed.push(*key);
                }
                Ok(Some(Ok(None))) => {
                    self.vector_dirty.remove(key);
                    completed.push(*key);
                }
                Ok(Some(Err(error))) => {
                    log::debug!("annotation geometry {key:?} failed: {error}");
                    self.vector_dirty.remove(key);
                    completed.push(*key);
                }
                Ok(None) => {}
                Err(_) => {
                    self.vector_dirty.remove(key);
                    completed.push(*key);
                }
            }
        }
        for key in completed {
            self.geometry_pending.remove(&key);
        }
    }

    /// Ensures the /AP bitmap for a non-vector annotation is being rendered at
    /// the current device scale, mirroring macOS `AnnotationLayer.renderAnnotation`.
    fn ensure_annotation_appearance(
        &mut self,
        actor: &PdfiumActor,
        page: usize,
        index: usize,
        raster_scale: f32,
        zoom_hold: bool,
    ) {
        let entry = self
            .annotation_appearances
            .entry((page, index))
            .or_default();
        if entry.pending.is_some() {
            return;
        }
        if entry.rgba.is_some()
            && (zoom_hold
                || (entry.scale - raster_scale).abs() <= 0.005
                    && entry.generation == self.generation)
        {
            return;
        }
        let guard = RenderGuard::with_generation(true, ContentGeneration(self.content_generation));
        let receiver = actor.render_annotation(
            PageId(page as u32),
            index,
            raster_scale,
            guard.clone(),
        );
        entry.pending = Some((receiver, guard, raster_scale, self.generation));
    }

    fn poll_annotation_appearances(&mut self, ctx: &Context) {
        let mut finished = Vec::new();
        let mut next_key = self.appearance_key_seq;
        for (key, entry) in &mut self.annotation_appearances {
            let Some((receiver, _guard, requested_scale, requested_generation)) =
                entry.pending.as_mut()
            else {
                continue;
            };
            match receiver.try_recv() {
                Ok(Some(Ok(Some(appearance)))) => {
                    entry.rgba = Some(Arc::new(raster_to_rgba_bytes(&appearance.raster)));
                    entry.width = appearance.raster.width;
                    entry.height = appearance.raster.height;
                    entry.content_offset = appearance.content_offset;
                    entry.image_size = appearance.image_size;
                    entry.scale = *requested_scale;
                    entry.generation = *requested_generation;
                    entry.texture_key = next_key;
                    next_key += 1;
                    finished.push(*key);
                }
                Ok(Some(Ok(None))) | Ok(Some(Err(_))) | Err(_) => finished.push(*key),
                Ok(None) => {}
            }
        }
        for key in &finished {
            if let Some(entry) = self.annotation_appearances.get_mut(key) {
                entry.pending = None;
            }
        }
        self.appearance_key_seq = next_key;
        if !finished.is_empty() {
            ctx.request_repaint();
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
        let page = edit.page;
        self.pending_edits.enqueue(EditRequest::Annotation(edit));
        self.pending_edits.flush(actor);
        self.annotations_changed = true;
        self.refresh_annotation_page(actor, page);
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
        self.pending_edits.begin_preview();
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
        let point = screen_to_page_point(pos, self.view_page_rect(rect, page, scale), scale);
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
        let page_id = PageId(page as u32);
        self.pending_edits
            .enqueue(EditRequest::RemoveAnnotation {
                page: page_id,
                index: target.index,
            });
        self.pending_edits.flush(actor);
        self.annotations_changed = true;
        self.refresh_annotation_page(actor, page_id);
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
        let view_rect = self.view_page_rect(rect, page, scale);
        let screen_points: Vec<Pos2> = points
            .iter()
            .map(|point| page_to_view(*point, view_rect, page_size, scale))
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
        self.pending_edits.begin_preview();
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
        let page_id = PageId(page as u32);
        let edit = arc_pdf_model::FillSignEdit {
            page: page_id,
            tool,
            rect: arc_pdf_model::Rect::new(point.x, point.y, size.0, size.1),
            text,
            points: Vec::new(),
            color: (0.0, 0.0, 0.0),
            font_size: 14.0,
            image_bytes,
        };
        self.pending_edits.enqueue(EditRequest::FillSign(edit));
        self.pending_edits.flush(actor);
        self.annotations_changed = true;
        self.refresh_annotation_page(actor, page_id);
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
            self.objects.commit_form_editor(actor, &mut self.pending_edits);
            self.objects.request_snapshot(actor);
        } else if cancelled {
            self.objects.cancel_form_editor();
        }
    }

    fn pointer_env(&self, ctx: &Context, viewport: Rect) -> input::PointerEnv {
        let modal_open = ctx.any_popup_open()
            || ctx.memory(|memory| {
                memory.areas().visible_layer_ids().into_iter().any(|layer| {
                    if layer.id == egui::Id::unique("selection_overlays") {
                        return false;
                    }
                    matches!(layer.order, egui::Order::Foreground | egui::Order::Middle)
                })
            });
        let mut overlay_rects = self.overlays.blocking_rects();
        overlay_rects.extend(self.floating_rects.iter().copied());
        let other_widget_drag = ctx
            .dragged_id()
            .is_some_and(|id| !self.page_ids.contains(&id));
        input::PointerEnv {
            viewport,
            modal_open,
            other_widget_drag,
            overlay_rects,
            other_area_rects: Vec::new(),
        }
    }

    fn replay_deferred_form_miss(
        &mut self,
        actor: &PdfiumActor,
        ctx: &Context,
        pending: PendingFormProbe,
    ) {
        match pending.fallback {
            FormProbeFallback::Text => {
                let anchor = PagePoint {
                    page: pending.page,
                    x: pending.press_point.x,
                    y: pending.press_point.y,
                };
                self.begin_selection(actor, anchor, false, pending.press, pending.rect);
                if !input::click_within_threshold(
                    pending.press,
                    pending.release,
                    input::CLICK_DISTANCE_THRESHOLD,
                ) {
                    let head = PagePoint {
                        page: pending.page,
                        x: pending.release_point.x,
                        y: pending.release_point.y,
                    };
                    self.selection.head = Some(head);
                    self.request_drag_selection(actor, anchor, head);
                }
                self.finish_selection(actor, ctx);
            }
            FormProbeFallback::PointAnnotation => {
                self.commit_point_annotation(actor, pending.page, pending.release_point);
            }
            FormProbeFallback::FillSign => {
                self.begin_fillsign(actor, pending.page, pending.release_point);
            }
            FormProbeFallback::Eraser => {
                self.erase_annotation_at(
                    actor,
                    pending.page,
                    pending.rect,
                    pending.scale,
                    pending.release,
                );
            }
        }
    }

    fn handle_page_press(
        &mut self,
        actor: &PdfiumActor,
        page: usize,
        rect: Rect,
        transform: &input::PageTransform,
        router: &input::PageRouter,
        pos: Pos2,
        tool: input::PageTool,
        time: f64,
    ) {
        let point = transform.screen_to_unrotated(pos);
        let hit = router.top(pos, tool).map(|hit| hit.owner.clone());
        let form_hit = matches!(hit, Some(input::Owner::Form { .. }));
        let form_probe = !form_hit
            && !matches!(
                hit,
                Some(input::Owner::Link { .. }) | Some(input::Owner::Annotation { .. })
            )
            && self.form_index.state(page) != input::FormPageState::Loaded;
        self.pointer_press = Some(PointerPress {
            pos,
            page,
            time,
            button: egui::PointerButton::Primary,
            form_hit,
            form_probe,
        });
        self.pending_markup_click = None;
        self.ink_drag = None;
        self.pending_link_click = None;
        match hit {
            Some(input::Owner::Link { target, .. }) => {
                self.clear_selection();
                self.overlays.dismiss_annotation();
                self.pending_link_click = Some((pos, target));
            }
            Some(input::Owner::Annotation {
                page: hit_page,
                index,
                subtype,
            }) if hit_page == page => {
                self.clear_selection();
                match annotation_panel_style(subtype) {
                    crate::overlays::AnnotationPanelStyle::Markup => {
                        self.pending_markup_click = Some((page, index, pos));
                    }
                    _ => {
                        self.select_annotation(page, index);
                        if subtype == AnnotationSubtype::Ink {
                            self.pending_edits.begin_preview();
                            self.ink_drag = Some((page, index, pos, Vec2::ZERO));
                        }
                    }
                }
            }
            Some(input::Owner::Form { .. }) => {
                self.clear_selection();
                self.overlays.dismiss_annotation();
            }
            _ if form_probe => {
                self.clear_selection();
                self.overlays.dismiss_annotation();
            }
            _ => {
                self.begin_selection(
                    actor,
                    PagePoint {
                        page,
                        x: point.x,
                        y: point.y,
                    },
                    false,
                    pos,
                    rect,
                );
            }
        }
    }

    fn handle_page_release(
        &mut self,
        actor: &PdfiumActor,
        ctx: &Context,
        page: usize,
        rect: Rect,
        transform: &input::PageTransform,
        pos: Pos2,
    ) {
        if let Some((press, target)) = self.pending_link_click.take() {
            if input::click_within_threshold(press, pos, input::CLICK_DISTANCE_THRESHOLD) {
                self.pending_overlay_action = Some(match target {
                    arc_pdfium::LinkTarget::Uri(url) => {
                        crate::overlays::OverlayAction::OpenUri(url)
                    }
                    arc_pdfium::LinkTarget::Destination { page, y } => {
                        crate::overlays::OverlayAction::GoToDestination { page, y }
                    }
                });
                self.clear_selection();
            }
        }
        if let Some((pending_page, index, _)) = self.pending_markup_click.take() {
            if pending_page == page {
                self.select_annotation(pending_page, index);
            }
        }
        if let Some((ink_page, index, _, delta)) = self.ink_drag.take() {
            if delta.x.abs() > 0.01 || delta.y.abs() > 0.01 {
                self.commit_ink_visual_delta(ink_page, index, delta);
                let page_id = PageId(ink_page as u32);
                self.pending_edits.enqueue(EditRequest::MoveInk {
                    page: page_id,
                    index,
                    dx: delta.x,
                    dy: -delta.y,
                });
                self.pending_edits.flush(actor);
                self.annotations_changed = true;
                self.refresh_annotation_page(actor, page_id);
            }
        }
        if let Some(pending) = self.pending_hit.as_mut() {
            let gesture_page = pending.pending.token.page;
            let inside = gesture_page == page && rect.contains(pos);
            let point = inside.then(|| transform.screen_to_unrotated(pos));
            pending.pending.gesture.on_release(pos, point, inside);
        }
        if self.selection.anchor.is_some()
            || self.selection_pending.is_some()
            || self.pending_hit.is_some()
        {
            self.finish_selection(actor, ctx);
        }
        if let Some(press) = self.pointer_press.filter(|press| press.page == page) {
            let click = input::click_within_threshold(
                press.pos,
                pos,
                input::CLICK_DISTANCE_THRESHOLD,
            );
            let point = transform.screen_to_unrotated(pos);
            if press.form_hit {
                if click {
                    self.objects.form_field_at(actor, page, point);
                }
            } else if press.form_probe {
                let press_point = transform.screen_to_unrotated(press.pos);
                let probe_point = if click { point } else { press_point };
                let fallback = if !click {
                    FormProbeFallback::Text
                } else if self.fillsign_tool.is_some() {
                    FormProbeFallback::FillSign
                } else {
                    match self.markup_tool {
                        crate::workmode_toolbar::MarkupTool::Note
                        | crate::workmode_toolbar::MarkupTool::Emoji => {
                            FormProbeFallback::PointAnnotation
                        }
                        crate::workmode_toolbar::MarkupTool::Eraser => FormProbeFallback::Eraser,
                        _ => FormProbeFallback::Text,
                    }
                };
                self.objects.form_field_at(actor, page, probe_point);
                self.pending_form_probe = Some(PendingFormProbe {
                    page,
                    press: press.pos,
                    release: pos,
                    rect,
                    scale: transform.scale,
                    press_point,
                    release_point: point,
                    probe_point,
                    fallback,
                });
            } else if click {
                if self.fillsign_tool.is_some() {
                    self.begin_fillsign(actor, page, point);
                } else {
                    match self.markup_tool {
                        crate::workmode_toolbar::MarkupTool::Note
                        | crate::workmode_toolbar::MarkupTool::Emoji => {
                            self.commit_point_annotation(actor, page, point);
                        }
                        crate::workmode_toolbar::MarkupTool::Eraser => {
                            self.erase_annotation_at(actor, page, rect, transform.scale, pos);
                        }
                        _ => {}
                    }
                }
            }
        }
        self.pointer_press = None;
    }

    fn finalize_pointer_release(&mut self, actor: &PdfiumActor, ctx: &Context, pos: Pos2) {
        if let Some((press, target)) = self.pending_link_click.take() {
            if input::click_within_threshold(press, pos, input::CLICK_DISTANCE_THRESHOLD) {
                self.pending_overlay_action = Some(match target {
                    arc_pdfium::LinkTarget::Uri(url) => {
                        crate::overlays::OverlayAction::OpenUri(url)
                    }
                    arc_pdfium::LinkTarget::Destination { page, y } => {
                        crate::overlays::OverlayAction::GoToDestination { page, y }
                    }
                });
                self.clear_selection();
            }
        }
        if let Some((page, index, _)) = self.pending_markup_click.take() {
            self.select_annotation(page, index);
        }
        if let Some((page, index, _, delta)) = self.ink_drag.take() {
            if delta.x.abs() > 0.01 || delta.y.abs() > 0.01 {
                self.commit_ink_visual_delta(page, index, delta);
                let page_id = PageId(page as u32);
                self.pending_edits.enqueue(EditRequest::MoveInk {
                    page: page_id,
                    index,
                    dx: delta.x,
                    dy: -delta.y,
                });
                self.pending_edits.flush(actor);
                self.annotations_changed = true;
                self.refresh_annotation_page(actor, page_id);
            }
        }
        if self.selection.anchor.is_some()
            || self.selection_pending.is_some()
            || self.pending_hit.is_some()
        {
            self.finish_selection(actor, ctx);
        }
        self.pointer_press = None;
    }

    pub fn draw(&mut self, ui: &mut Ui, actor: &PdfiumActor, document_path: &std::path::Path) {
        let ctx = ui.ctx().clone();
        self.poll_pending_edits(actor);
        if !self.pending_edits.is_idle() {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        self.poll_annotations(actor, &ctx);
        self.poll_annotation_appearances(&ctx);
        self.poll_visible_metadata(&ctx);
        self.poll_hit_indexes(&ctx);
        self.poll_selection(actor, &ctx);
        self.poll_hover_cursor(&ctx);
        self.overlays.poll(&ctx, actor, &mut self.pending_edits);
        if let Some(crate::edit_objects::ObjectStatus::Image(raster)) =
            self.objects.poll(&ctx, actor, &mut self.pending_edits)
        {
            self.cache.store_extracted_image(&ctx, &raster);
        }
        if let Some(status) = self.objects.take_status() {
            // surfaced through the status bar by the host app
            self.last_status = Some(status);
        }
        if self.objects.form_field().is_some() {
            self.pending_form_probe = None;
        }
        if let Some((miss_page, miss_point)) = self.objects.take_form_probe_miss() {
            let matches_pending = self.pending_form_probe.is_some_and(|pending| {
                pending.page == miss_page
                    && pending.probe_point.x == miss_point.x
                    && pending.probe_point.y == miss_point.y
            });
            if matches_pending {
                if let Some(pending) = self.pending_form_probe.take() {
                    self.replay_deferred_form_miss(actor, &ctx, pending);
                }
            }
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
        let pointer_env = self.pointer_env(&ctx, viewport);
        let pointer = ui.input(|input| input::PagePointer::from_egui(input, &pointer_env));
        let hover_pos = pointer.hover_pos();
        let mut scroll_override = None;
        let mut horizontal_scroll_override = None;
        // pdfcraft's Command/Control+wheel zoom: take the raw factor of the
        // pass's own wheel/pinch events (never egui's already-eased `zoom_delta`)
        // and pay it out over successive frames with `WheelZoomEase`. Zoom
        // events never produce a scroll delta.
        let (zoom_modifier, line_speed, zoom_speed) = ui.ctx().options(|opt| {
            (
                opt.input_options.zoom_modifier,
                opt.input_options.line_scroll_speed,
                opt.input_options.scroll_zoom_speed,
            )
        });
        let (wheel_factor, wheel_at, plain_wheel) = ui.input(|input| {
            let mut factor = 1.0_f64;
            let mut at = None;
            let mut plain = false;
            for event in &input.events {
                match event {
                    egui::Event::Zoom(z) if z.is_finite() && *z > 0.0 => {
                        factor *= *z as f64;
                        at = pointer.pos;
                    }
                    egui::Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                        ..
                    } if modifiers.matches_any(zoom_modifier) => {
                        let points = match unit {
                            egui::MouseWheelUnit::Point => 1.0,
                            egui::MouseWheelUnit::Line => line_speed,
                            egui::MouseWheelUnit::Page => viewport.height(),
                        };
                        let log_factor = (zoom_speed * points * (delta.x + delta.y)) as f64;
                        if log_factor.is_finite() {
                            factor *= log_factor.exp();
                            at = pointer.pos;
                        }
                    }
                    egui::Event::MouseWheel { modifiers, .. }
                        if !modifiers.matches_any(zoom_modifier) =>
                    {
                        plain = true;
                    }
                    _ => {}
                }
            }
            (factor, at, plain)
        });
        if plain_wheel {
            self.wheel_zoom.stop();
        }
        let now = ui.input(|input| input.time);
        let frame_dt = ui.input(|input| input.stable_dt as f64);
        if let (Some(at), true) = (wheel_at, viewport.contains(wheel_at.unwrap_or(viewport.center())))
        {
            self.wheel_zoom.feed(wheel_factor, at, now, frame_dt);
        } else if (wheel_factor - 1.0).abs() > 1e-9 {
            let center = viewport.center();
            self.wheel_zoom.feed(wheel_factor, center, now, frame_dt);
        }
        if let Some((factor, anchor)) = self.wheel_zoom.step(now) {
            let old_scale = self.current_scale().max(f32::EPSILON);
            let clamped_scale =
                (old_scale as f64 * factor).clamp(MIN_SCALE as f64, MAX_SCALE as f64) as f32;
            if (clamped_scale - (old_scale as f64 * factor) as f32).abs() > 1e-5
                || ((clamped_scale - MIN_SCALE).abs() < 1e-5 && factor < 1.0)
                || ((clamped_scale - MAX_SCALE).abs() < 1e-5 && factor > 1.0)
            {
                // At a scale limit: drop the rest of the gesture so no owed zoom
                // keeps repainting and no anchor offset is computed against a
                // scale that cannot change.
                self.wheel_zoom.stop();
            }
            let new_scale = clamped_scale;
            if (new_scale - old_scale).abs() > 1e-5 {
                self.set_absolute_scale(new_scale);
                // Keep the document point under `anchor` still. pdfcraft clamps
                // the wheel anchor to the nearest point on the document so
                // off-page zooms do not slide the page out of view.
                let anchor = anchor.clamp(viewport.min, viewport.max);
                let anchor_y = anchor.y - viewport.top();
                let anchor_x = anchor.x - viewport.left();
                let ratio = new_scale / old_scale;
                let gap = PAGE_GAP_PT + ui.spacing().item_spacing.y;
                let new_scroll = self.anchored_scroll_offset(
                    self.scroll_offset,
                    anchor_y,
                    old_scale,
                    new_scale,
                    gap,
                );
                // Never hand egui an out-of-bounds offset: ScrollArea stores the
                // unclamped value and its rubber-band spring injects kinetic
                // velocity that keeps scrolling long after zoom ends.
                let max_scroll = (self.content_height(new_scale, gap) - viewport.height()).max(0.0);
                scroll_override = Some(new_scroll.clamp(0.0, max_scroll));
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
                let h = ((self.horizontal_scroll_offset + anchor_x - pad_old) * ratio - anchor_x
                    + pad_new)
                    .max(0.0);
                let max_h = (self.max_page_width() * new_scale - viewport.width()).max(0.0);
                horizontal_scroll_override = Some(h.clamp(0.0, max_h));
            }
        }
        if self.wheel_zoom.owes() {
            ui.ctx().request_repaint();
        }
        // pdfcraft's `thumbs.hold(pointer_zoom)`: hold sharp raster jobs while
        // a wheel zoom is in flight and draw the last settled picture stretched
        // to the current rect. Only once the zoom settles do we re-render at the
        // final scale, instead of cancelling and re-issuing every frame.
        let zoom_hold = self.wheel_zoom.owes() || (wheel_factor - 1.0).abs() > 1e-9;
        let available = viewport.size();
        let scale = self.scale_for(available);
        crate::logger::layout_log_throttled(
            "reader-before",
            16,
            format_args!(
                "viewport={available:?} zoom={:?} scale={scale:.5} last_scale={:.5} scroll_before={:.2} override={scroll_override:?} pending_restore={:?}",
                self.zoom_mode,
                self.last_scale,
                self.scroll_offset,
                self.pending_restore
            ),
        );
        // Sidebar/inspector width changes alter FitWidth/FitPage scale even
        // without a zoom gesture. Keep the document point at the top of the
        // viewport anchored so the PDF page does not jump vertically.
        if scroll_override.is_none()
            && self.initialized
            && self.last_scale > f32::EPSILON
            && (scale - self.last_scale).abs() > 1e-5
        {
            let gap = PAGE_GAP_PT + ui.spacing().item_spacing.y;
            let anchored = self.anchored_scroll_offset(
                self.scroll_offset,
                0.0,
                self.last_scale,
                scale,
                gap,
            );
            let max_scroll = (self.content_height(scale, gap) - viewport.height()).max(0.0);
            let adjusted = anchored.clamp(0.0, max_scroll);
            crate::logger::layout_log(format_args!(
                "fit-width anchor: scale {:.5}->{:.5} scroll {:.2}->{:.2} (clamped {:.2})",
                self.last_scale, scale, self.scroll_offset, anchored, adjusted
            ));
            scroll_override = Some(adjusted);
        }
        let pixels_per_point = ui.ctx().pixels_per_point();
        // pdfcraft: page rasters are rendered at device scale, so one raster
        // texel maps to one physical screen pixel instead of one egui point.
        let raster_scale = scale * pixels_per_point;
        self.update_scale(scale);

        let press_frame = pointer.primary_presses().next().is_some();
        let pointer_down = pointer.is_down();
        let selection_gesture = !self.edit_mode_active
            && !self.is_draw_markup()
            && self.markup_tool != crate::workmode_toolbar::MarkupTool::Hand;
        let press_on_page = pointer.primary_presses().any(|edge| {
            !edge.is_blocked()
                && self
                    .visible_page_rects
                    .iter()
                    .any(|(_, rect)| rect.contains(edge.pos))
        });
        if press_frame
            && !press_on_page
            && !pointer
                .primary_presses()
                .any(|edge| self.overlays.covers(edge.pos))
        {
            self.clear_selection();
            self.overlays.dismiss_annotation();
        }
        // Resolve hover against last frame's page rects so the hover card and
        // cursor react on the same frame the pointer moves.
        let hovered_page_point = if self.read_hover_active() && !pointer_down && !pointer.blocked.is_blocked() {
            hover_pos.and_then(|pos| {
                self.visible_page_rects
                    .iter()
                    .find(|(_, rect)| rect.contains(pos))
                    .map(|(page, rect)| {
                        let transform = self.page_transform(*page, *rect, scale);
                        (*page, transform.screen_to_unrotated(pos))
                    })
            })
        } else {
            None
        };
        if let Some((page, point)) = hovered_page_point {
            self.update_hover_cursor(actor, page, point);
        } else if !(pointer_down && selection_gesture) {
            self.clear_hover_state();
        }
        self.visible_page_rects.clear();
        let mut visible = HashSet::new();
        let mut first_visible = self.page_count();
        let go_to_page = self.pending_go_to_page.take();
        let go_to_offset = self.pending_go_to_offset.take();
        if let Some((page, y_offset)) = self.pending_restore.take() {
            // egui persists `ScrollArea::State` (including `offset_target` and
            // kinetic `vel`) across sessions. Keeping it makes opening a file
            // animate-scroll toward the previous session's target. Drop it so
            // the restore offset is applied instantly on the first frame.
            let probe_area = crate::scrollbar::ArcScrollArea::both()
                .id_salt("pdf_reader_pages");
            let area_id = probe_area.scroll_area_id(ui);
            ui.ctx().data_mut(|d| {
                d.remove::<egui::containers::scroll_area::State>(area_id);
            });
            let gap = PAGE_GAP_PT + ui.spacing().item_spacing.y;
            let page = page.min(self.page_count());
            let prefix = self.page_prefix_height.get(page).copied().unwrap_or(0.0);
            let target = prefix * scale as f64
                + page as f64 * gap as f64
                + y_offset as f64 * scale as f64;
            let max_scroll = (self.content_height(scale, gap) - viewport.height()).max(0.0);
            let clamped = (target as f32).clamp(0.0, max_scroll);
            scroll_override = Some(clamped);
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
        let mut frame_router = input::PageRouter::new();
        let tool = self.page_tool();
        let scroll_output = area.show_output(ui, |ui| {
            let content_origin = ui.cursor().min;
            let row_width = ui.available_width();
            let gap = PAGE_GAP_PT + ui.spacing().item_spacing.y;
            for page in 0..self.page_count() {
                let size = self
                    .info
                    .page_sizes
                    .get(page)
                    .copied()
                    .unwrap_or(arc_pdf_model::Size::new(612.0, 792.0));
                let page_size = Vec2::new(size.width * scale, size.height * scale);
                // Compute the y offset from an f64 prefix sum instead of
                // accumulating egui's f32 cursor over 1000+ pages: the
                // accumulated rounding changes with scale and jitters the
                // whole page stack during zoom, and breaks save/restore.
                let top = (self.page_prefix_height.get(page).copied().unwrap_or(0.0)
                    * scale as f64
                    + page as f64 * gap as f64) as f32;
                // Keep the page's centre aligned with the visible column when it
                // is narrower than the viewport (zoomed below fit-width).
                let top_left = Pos2::new(
                    content_origin.x + ((row_width - page_size.x) * 0.5).max(0.0),
                    content_origin.y + top,
                );
                let rect = Rect::from_min_size(top_left, page_size);
                let view_rect = self.view_page_rect(rect, page, scale);
                let response = ui.allocate_rect(rect, Sense::click_and_drag());
                // Advance the cursor for every page, including off-screen ones:
                // skipping this on culled pages makes their spacing smaller
                // (only egui's item_spacing), so gaps change as pages enter
                // the viewport and every scroll-offset calculation drifts.
                ui.add_space(PAGE_GAP_PT);
                if response.secondary_clicked() {
                    let pos = pointer
                        .edges
                        .iter()
                        .rev()
                        .find(|edge| {
                            edge.kind == input::PointerEdgeKind::Release
                                && edge.button == Some(egui::PointerButton::Secondary)
                                && !edge.is_blocked()
                        })
                        .map(|edge| edge.pos)
                        .or(pointer.pos);
                    if let Some(pos) = pos {
                        self.overlays.open_context(
                            pos,
                            self.selected_text().unwrap_or_default(),
                            document_path.to_path_buf(),
                        );
                    }
                }
                self.page_ids.insert(response.id);
                let pointer_in_page = pointer.pos.is_some_and(|pos| rect.contains(pos))
                    || pointer
                        .edges
                        .iter()
                        .any(|edge| !edge.is_blocked() && rect.contains(edge.pos));
                let router = if pointer_in_page {
                    self.page_router(page, rect, scale)
                } else {
                    input::PageRouter::new()
                };
                if pointer_in_page {
                    frame_router.extend(router.hits().iter().cloned());
                }
                if !self.edit_mode_active {
                    let page_transform = self.page_transform(page, rect, scale);
                    for edge in &pointer.edges {
                        if edge.is_blocked() || !rect.contains(edge.pos) {
                            continue;
                        }
                        if edge.is_primary_press() {
                            if selection_gesture {
                                let now = ui.input(|input| input.time);
                                self.handle_page_press(
                                    actor,
                                    page,
                                    rect,
                                    &page_transform,
                                    &router,
                                    edge.pos,
                                    tool,
                                    now,
                                );
                            } else {
                                self.pointer_press = Some(PointerPress {
                                    pos: edge.pos,
                                    page,
                                    time: ui.input(|input| input.time),
                                    button: egui::PointerButton::Primary,
                                    form_hit: false,
                                    form_probe: false,
                                });
                            }
                        } else if edge.is_primary_release() {
                            self.handle_page_release(
                                actor,
                                &ctx,
                                page,
                                rect,
                                &page_transform,
                                edge.pos,
                            );
                        }
                    }
                    if selection_gesture {
                        if let Some(pos) = pointer.pos {
                            if let Some((pending_page, _, press)) = self.pending_markup_click {
                                if pending_page == page && input::markup_drag_exceeded(press, pos)
                                {
                                    self.pending_markup_click = None;
                                    let start = page_transform.screen_to_unrotated(press);
                                    self.begin_selection(
                                        actor,
                                        PagePoint {
                                            page: pending_page,
                                            x: start.x,
                                            y: start.y,
                                        },
                                        false,
                                        press,
                                        rect,
                                    );
                                }
                            }
                            if let Some((ink_page, ink_index, last_pos, delta)) = self.ink_drag {
                                if ink_page == page {
                                    let previous = page_transform.screen_to_unrotated(last_pos);
                                    let current = page_transform.screen_to_unrotated(pos);
                                    let dx = current.x - previous.x;
                                    let dy = current.y - previous.y;
                                    if dx.abs() > 0.01 || dy.abs() > 0.01 {
                                        self.ink_drag = Some((
                                            ink_page,
                                            ink_index,
                                            pos,
                                            delta + Vec2::new(dx, dy),
                                        ));
                                    }
                                }
                            }
                            if pointer_down && rect.contains(pos) {
                                if let Some(anchor) = self.selection.anchor {
                                    if anchor.page == page {
                                        let point = page_transform.screen_to_unrotated(pos);
                                        let head = PagePoint {
                                            page,
                                            x: point.x,
                                            y: point.y,
                                        };
                                        if self.selection.head.is_none_or(|last| {
                                            last.distance(head)
                                                >= input::SELECTION_SAMPLE_DISTANCE
                                        }) {
                                            self.selection.head = Some(head);
                                            self.request_drag_selection(actor, anchor, head);
                                        }
                                    }
                                }
                            }
                        }
                        if let Some(pending) = self.pending_hit.as_mut() {
                            if pending.pending.token.page == page {
                                if let Some(pos) = pointer.pos {
                                    let inside = rect.contains(pos);
                                    let point = inside.then(|| page_transform.screen_to_unrotated(pos));
                                    pending.pending.gesture.on_move(pos, point, inside);
                                }
                            }
                        }
                        if response.double_clicked() {
                            if let Some(pos) = pointer.pos.filter(|pos| rect.contains(*pos)) {
                                let text_hit = self.form_index.state(page)
                                    == input::FormPageState::Loaded
                                    && matches!(
                                        router.top(pos, tool).map(|hit| &hit.owner),
                                        None | Some(input::Owner::Text { .. })
                                    );
                                if text_hit {
                                    let point = page_transform.screen_to_unrotated(pos);
                                    self.begin_selection(
                                        actor,
                                        PagePoint {
                                            page,
                                            x: point.x,
                                            y: point.y,
                                        },
                                        true,
                                        pos,
                                        rect,
                                    );
                                    self.finish_selection(actor, &ctx);
                                }
                            }
                        }
                    }
                }
                if self.edit_mode_active {
                    self.objects.request_page(actor, page);
                }
                if !self.edit_mode_active {
                    if response.drag_started() && self.markup_draft.is_none() && self.is_draw_markup() {
                        let press = pointer.origin;
                        if let Some(press) = press.filter(|pos| rect.contains(*pos)) {
                            let point = screen_to_page_point(press, view_rect, scale);
                            self.pending_edits.begin_preview();
                            self.markup_draft = Some((page, vec![point]));
                        }
                    }
                    if let Some((draft_page, points)) = self.markup_draft.as_mut() {
                        if *draft_page == page && response.dragged() {
                            if let Some(pos) = pointer.pos.filter(|pos| rect.contains(*pos)) {
                                let point = screen_to_page_point(pos, view_rect, scale);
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
                if response.clicked() && self.edit_mode_active {
                    if let Some(pos) = pointer.pos.filter(|pos| rect.contains(*pos)) {
                        let point = screen_to_page_point(pos, view_rect, scale);
                        if self.objects.select(actor, page, point) {
                            // Inspector panel is queued by the object state.
                        } else if self.inspector_hint
                            == Some(crate::inspector::InspectorPanel::Text)
                        {
                            self.pending_create_text = Some((page, point));
                            self.objects.create_text(&mut self.pending_edits, page, point);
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
                        if let Some(pos) = pointer.pos.filter(|pos| rect.contains(*pos)) {
                            self.objects.begin_drag(page, screen_to_page_point(pos, view_rect, scale));
                        }
                    }
                    if response.dragged() {
                        if let Some(pos) = pointer.pos.filter(|pos| rect.contains(*pos)) {
                            self.objects.update_drag(screen_to_page_point(pos, view_rect, scale));
                        }
                    }
                    if response.drag_stopped() {
                        self.objects.commit_drag(&mut self.pending_edits);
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
                    zoom_hold,
                );
                self.draw_page(
                    ui,
                    rect,
                    page,
                    Vec2::new(size.width, size.height),
                    scale,
                    raster_scale,
                    zoom_hold,
                );
                self.draw_annotations(
                    ui,
                    actor,
                    rect,
                    page,
                    Vec2::new(size.width, size.height),
                    scale,
                    raster_scale,
                    zoom_hold,
                );
                self.draw_read_hover(ui, rect, page, Vec2::new(size.width, size.height), scale);
                self.draw_selected_annotation(ui, rect, page, Vec2::new(size.width, size.height), scale);
                if self.edit_mode_active {
                    self.objects.paint(ui, page, rect, scale);
                }
                self.paint_markup_draft(ui, page, rect, Vec2::new(size.width, size.height), scale);
            }
        });
        if let Some(pos) = pointer.released {
            if let Some(gesture_page) = self
                .pending_hit
                .as_ref()
                .map(|pending| pending.pending.token.page)
            {
                let rect = self
                    .visible_page_rects
                    .iter()
                    .find(|(p, _)| *p == gesture_page)
                    .map(|(_, rect)| *rect);
                let inside = rect.is_some_and(|rect| rect.contains(pos));
                let point = if inside {
                    rect.map(|rect| {
                        self.page_transform(gesture_page, rect, self.current_scale())
                            .screen_to_unrotated(pos)
                    })
                } else {
                    None
                };
                if let Some(pending) = self.pending_hit.as_mut() {
                    pending.pending.gesture.on_release(pos, point, inside);
                }
            }
            self.finalize_pointer_release(actor, &ctx, pos);
        }
        let scroll_offset = scroll_output.state.clamped_offset().y;
        crate::logger::layout_log_throttled(
            "reader-after",
            16,
            format_args!(
                "unclamped={:.2} clamped={:.2} vel={:.2} viewport_h={:.2} content_h={:.2} scale={scale:.5}",
                scroll_output.state.unclamped_offset().y,
                scroll_offset,
                scroll_output.state.velocity().y,
                viewport.height(),
                self.content_height(scale, PAGE_GAP_PT + ui.spacing().item_spacing.y),
            ),
        );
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
        if !zoom_hold {
            self.cache.prune(&visible, self.generation);
        }
        self.request_visible_metadata(actor, &visible);
        let selection_drag = pointer_down && selection_gesture && self.selection.anchor.is_some();
        let capture = if selection_drag {
            Some(CursorIcon::Text)
        } else {
            self.tool_cursor_icon()
        };
        let cursor = input::PageCursor::resolve(
            &frame_router,
            &pointer,
            tool,
            capture,
            self.hover_text_hint,
            None,
        );
        self.frame_cursor = Some((
            cursor.clone(),
            pointer.pos.is_some_and(|pos| viewport.contains(pos)),
        ));
        if pointer.blocked == input::PointerBlock::None
            && pointer.pos.is_some_and(|pos| viewport.contains(pos))
        {
            ui.ctx().set_cursor_icon(cursor.icon);
        }
        self.draw_fillsign_prompt(&ctx, actor);
        self.draw_form_editor(&ctx, actor);
        let page_textures: Vec<(Rect, egui::TextureId, Rect)> = self
            .visible_page_rects
            .iter()
            .filter_map(|(page, rect)| {
                self.cache
                    .pages
                    .get(page)
                    .and_then(|entry| entry.handle.as_ref())
                    .map(|handle| (*rect, handle.id(), *rect))
            })
            .collect();
        let scale = self.current_scale();
        let markup_screen_bounds = self.overlays.markup_bounds().and_then(|(page, bounds)| {
            self.visible_page_rects
                .iter()
                .find(|(visible_page, _)| *visible_page == page)
                .map(|(_, rect)| {
                    let view_rect = self.view_page_rect(*rect, page, scale);
                    page_view_rect(
                        arc_pdf_model::Rect::new(
                            bounds.min.x,
                            bounds.min.y,
                            bounds.width(),
                            bounds.height(),
                        ),
                        view_rect,
                        scale,
                    )
                })
        });
        let annotation_screen_bounds =
            self.overlays
                .selected_annotation()
                .and_then(|(page, index)| {
                    let annot = self.annotations.iter().find(|annot| {
                        annot.page.0 as usize == page && annot.index == index
                    })?;
                    let (_, rect) = self
                        .visible_page_rects
                        .iter()
                        .find(|(visible_page, _)| *visible_page == page)?;
                    let height = self.info.page_sizes.get(page)?.height;
                    let view_rect = self.view_page_rect(*rect, page, scale);
                    Some(page_view_rect(
                        annotation_rect_at(annot, height),
                        view_rect,
                        scale,
                    ))
                });
        let overlay_action = self.overlays.ui(
            ui,
            actor,
            &mut self.pending_edits,
            markup_screen_bounds,
            annotation_screen_bounds,
            |point| {
                page_textures
                    .iter()
                    .find(|(rect, _, _)| rect.contains(point))
                    .or_else(|| page_textures.first())
                    .map(|(_, id, source_rect)| (*id, *source_rect))
            },
            self.target_format,
        );
        let markup_created = self.overlays.take_markup_created();
        let annotation_updated = self.overlays.take_annotation_updated();
        let annotation_deleted = self.overlays.take_annotation_deleted();
        let mut changed_pages = Vec::new();
        if let Some(page) = markup_created {
            self.annotations_changed = true;
            self.clear_selection();
            changed_pages.push(page);
        }
        if let Some(page) = annotation_updated {
            self.annotations_changed = true;
            changed_pages.push(page);
        }
        if let Some(page) = annotation_deleted {
            self.annotations_changed = true;
            changed_pages.push(page);
        }
        if !changed_pages.is_empty() {
            let impact = EditImpact::pages(
                Scope::Comments,
                changed_pages
                    .into_iter()
                    .map(|page| PageId(page as u32)),
            );
            self.apply_impact_refresh(actor, &impact);
        }
        if let Some(action) = overlay_action {
            self.pending_overlay_action = Some(action);
        }
        self.pending_edits.flush(actor);
        if !self.pending_edits.is_idle() {
            ctx.request_repaint_after(Duration::from_millis(16));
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
        &mut self,
        ui: &mut Ui,
        actor: &PdfiumActor,
        page_rect: Rect,
        page: usize,
        page_size: Vec2,
        scale: f32,
        raster_scale: f32,
        zoom_hold: bool,
    ) {
        let mut batch = PaintBatch::new();
        let view_rect = self.view_page_rect(page_rect, page, scale);
        // Square / Circle / Line use native vector layers; every other subtype
        // (including Ink) uses its flattened /AP bitmap.
        let mut bitmap_annotations = Vec::new();
        for annotation in self
            .annotations
            .iter()
            .filter(|annotation| annotation.page.0 as usize == page)
        {
            let blend = PaintBlendMode::Multiply;
            match annotation.subtype {
                AnnotationSubtype::Ink => {
                    let drag_delta = self
                        .ink_drag
                        .filter(|(drag_page, drag_index, _, _)| {
                            *drag_page == page && *drag_index == annotation.index
                        })
                        .map(|(_, _, _, delta)| delta)
                        .unwrap_or(Vec2::ZERO);
                    let blend = if annotation.blend_mode.eq_ignore_ascii_case("multiply") {
                        PaintBlendMode::Multiply
                    } else {
                        PaintBlendMode::Alpha
                    };
                    if let Some(VectorGeometry::Ink {
                        strokes,
                        stroke,
                        line_width,
                    }) = self
                        .vector_geometry
                        .get(&(page, annotation.index))
                        .map(|entry| &entry.geometry)
                    {
                        let rgb = stroke.unwrap_or(Rgb { r: 0.0, g: 0.0, b: 0.0 });
                        let color = effective_color((rgb.r, rgb.g, rgb.b), annotation.alpha);
                        let width = (line_width.max(0.5) * scale).max(1.0);
                        for stroke in strokes {
                            let points: Vec<Pos2> = stroke
                                .iter()
                                .map(|point| {
                                    let shifted = arc_pdf_model::Vec2::new(
                                        point.x + drag_delta.x,
                                        point.y - drag_delta.y,
                                    );
                                    page_to_view(shifted, view_rect, page_size, scale)
                                })
                                .collect();
                            if points.len() >= 2 {
                                batch = batch.polyline(points, width, color, blend);
                            }
                        }
                    }
                }
                AnnotationSubtype::Square | AnnotationSubtype::Circle | AnnotationSubtype::Line => {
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
                                    .map(|point| page_to_view(*point, view_rect, page_size, scale))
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
                _ => bitmap_annotations.push((
                    annotation.index,
                    annotation.rect,
                    annotation.subtype,
                    annotation.blend_mode.clone(),
                )),
            }
        }

        for (index, rect, subtype, blend_mode) in bitmap_annotations {
            self.ensure_annotation_appearance(actor, page, index, raster_scale, zoom_hold);
            let Some(entry) = self.annotation_appearances.get(&(page, index)) else {
                continue;
            };
            let Some(rgba) = entry.rgba.as_ref() else {
                continue;
            };
            // macOS `AnnotationLayer.applyRenderResult` adds `contentOffset`
            // in PDF's bottom-left (y-up) space, while `AnnotationSnapshot.rect`
            // is top-left (y-down). Convert the expanded /AP frame back to a
            // top-left rect before mapping it into egui's screen space.
            let expanded = annotation_appearance_rect(
                rect,
                entry.content_offset,
                entry.image_size,
                view_rect,
                scale,
            );
            let blend = if subtype == AnnotationSubtype::Widget
                || blend_mode.eq_ignore_ascii_case("multiply")
            {
                PaintBlendMode::Multiply
            } else {
                PaintBlendMode::Alpha
            };
            batch = batch.texture(
                expanded,
                entry.texture_key,
                rgba.clone(),
                entry.width,
                entry.height,
                blend,
            );
        }

        for hit in self.search_hits.iter().filter(|hit| hit.page.0 as usize == page) {
            let (origin, max_corner) = model_rect_corners(hit.rect);
            let min = page_to_view(origin, view_rect, page_size, scale);
            let max = page_to_view(max_corner, view_rect, page_size, scale);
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
                let screen = page_view_rect(*rect, view_rect, scale);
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

    fn draw_read_hover(
        &self,
        ui: &mut Ui,
        page_rect: Rect,
        page: usize,
        page_size: Vec2,
        scale: f32,
    ) {
        if !self.read_hover_active() {
            return;
        }
        let Some(hover) = (match &self.cached_element {
            HoverElement::Annotation(hover) if hover.page == page && hover.shows_outline() => {
                Some(hover.clone())
            }
            _ => None,
        }) else {
            return;
        };
        // macOS `showHoverDashedOutline` skips the annotation already selected.
        if self.overlays.selected_annotation() == Some((page, hover.index)) {
            return;
        }
        self.draw_annotation_card(ui, page_rect, page, page_size, scale, &hover, false);
    }

    fn draw_selected_annotation(
        &self,
        ui: &mut Ui,
        page_rect: Rect,
        page: usize,
        page_size: Vec2,
        scale: f32,
    ) {
        let Some((selected_page, selected_index)) = self.overlays.selected_annotation() else {
            return;
        };
        if selected_page != page {
            return;
        }
        let Some(annot) = self
            .annotations
            .iter()
            .find(|annot| annot.page.0 as usize == page && annot.index == selected_index)
        else {
            return;
        };
        if annot.subtype == AnnotationSubtype::Ink {
            let drag_delta = self
                .ink_drag
                .filter(|(drag_page, drag_index, _, _)| {
                    *drag_page == page && *drag_index == annot.index
                })
                .map(|(_, _, _, delta)| delta * scale)
                .unwrap_or(Vec2::ZERO);
            let view_rect = self.view_page_rect(page_rect, page, scale);
            let outline = page_view_rect(annot.rect, view_rect, scale)
                .translate(drag_delta)
                .expand(4.0)
                .intersect(page_rect);
            let painter = ui.painter();
            let border = Color32::from_rgb(0x4C, 0xA8, 0xFF);
            painter.rect_stroke(outline, 0.0, Stroke::new(1.0, border), egui::StrokeKind::Inside);
            for corner in [
                outline.min,
                Pos2::new(outline.max.x, outline.min.y),
                outline.max,
                Pos2::new(outline.min.x, outline.max.y),
            ] {
                let handle = Rect::from_center_size(corner, Vec2::splat(5.0));
                painter.rect_filled(handle, 0.0, Color32::WHITE);
                painter.rect_stroke(handle, 0.0, Stroke::new(1.0, border), egui::StrokeKind::Inside);
            }
            return;
        }
        let hover = ReadHover::from_annotation(page, annot);
        if hover.shows_outline() {
            self.draw_annotation_card(ui, page_rect, page, page_size, scale, &hover, true);
        }
    }

    fn draw_annotation_card(
        &self,
        ui: &mut Ui,
        page_rect: Rect,
        page: usize,
        page_size: Vec2,
        scale: f32,
        hover: &ReadHover,
        selected: bool,
    ) {
        let view_rect = self.view_page_rect(page_rect, page, scale);
        let outline = if hover.is_border_only() || hover.quads.is_empty() {
            // ReadHover::rect comes from AnnotationSnapshot::rect (top-left).
            let view = page_view_rect(hover.rect, view_rect, scale);
            let inset = HOVER_STAMP_INSET * scale;
            view.expand(inset)
        } else {
            let mut union: Option<Rect> = None;
            for quad in &hover.quads {
                let points = quad_view_points(quad, view_rect, page_size, scale);
                let min = Pos2::new(
                    points.iter().map(|p| p.x).fold(f32::INFINITY, f32::min),
                    points.iter().map(|p| p.y).fold(f32::INFINITY, f32::min),
                );
                let max = Pos2::new(
                    points.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max),
                    points.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max),
                );
                let rect = Rect::from_min_max(min, max);
                union = Some(match union {
                    Some(current) => current.union(rect),
                    None => rect,
                });
            }
            union.map_or_else(
                || page_view_rect(hover.rect, view_rect, scale),
                |rect| rect,
            )
        };
        let margin = if hover.subtype == AnnotationSubtype::Text {
            0.0
        } else {
            HOVER_ANNOT_MARGIN * scale
        };
        let outlines: Vec<Rect> = if selected && !hover.quads.is_empty() && !hover.is_border_only() {
            hover
                .quads
                .iter()
                .map(|quad| {
                    let points = quad_view_points(quad, view_rect, page_size, scale);
                    let min = Pos2::new(
                        points.iter().map(|p| p.x).fold(f32::INFINITY, f32::min),
                        points.iter().map(|p| p.y).fold(f32::INFINITY, f32::min),
                    );
                    let max = Pos2::new(
                        points.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max),
                        points.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max),
                    );
                    Rect::from_min_max(min, max)
                        .expand(margin)
                        .intersect(page_rect)
                })
                .collect()
        } else {
            let expanded = if hover.is_border_only() {
                outline
            } else {
                outline.expand(margin)
            };
            vec![expanded.intersect(page_rect)]
        };

        let alpha = if selected || hover.is_border_only() {
            1.0
        } else {
            0.5
        };
        let (r, g, b) = hover.dash_rgb(ui.visuals().dark_mode);
        let dash_color = Color32::from_rgba_unmultiplied(r, g, b, (alpha * 255.0) as u8);
        let stroke = Stroke::new((HOVER_BORDER_WIDTH * scale).max(0.6), dash_color);
        for outline in outlines {
            ui.painter().extend(Shape::dashed_line(
                &rounded_rect_path(outline, (HOVER_CORNER_RADIUS * scale).max(1.0)),
                stroke,
                HOVER_DASH[0] * scale,
                HOVER_DASH[1] * scale,
            ));
        }

        if selected || hover.contents.is_empty() {
            return;
        }
        let bubble_color = Color32::from_rgb(
            (hover.color.0.clamp(0.0, 1.0) * 255.0) as u8,
            (hover.color.1.clamp(0.0, 1.0) * 255.0) as u8,
            (hover.color.2.clamp(0.0, 1.0) * 255.0) as u8,
        );
        let max_text_width = HOVER_BUBBLE_MAX_WIDTH - 2.0 * HOVER_BUBBLE_PAD;
        let galley = ui.fonts_mut(|fonts| {
            fonts.layout_job(egui::text::LayoutJob::simple(
                hover.contents.clone(),
                FontId::proportional(8.0),
                Color32::WHITE,
                max_text_width,
            ))
        });
        let bubble_size = Vec2::new(
            galley.size().x + 2.0 * HOVER_BUBBLE_PAD,
            galley.size().y + 2.0 * HOVER_BUBBLE_PAD,
        );
        let bubble_top = outline.min.y - HOVER_BUBBLE_GAP - HOVER_BUBBLE_TAIL - bubble_size.y;
        let body = Rect::from_min_size(
            Pos2::new(outline.center().x - bubble_size.x * 0.5, bubble_top),
            bubble_size,
        );
        let painter = ui.painter();
        painter.rect_filled(body, 4.0, bubble_color);
        let center_x = body.center().x;
        painter.add(Shape::convex_polygon(
            vec![
                Pos2::new(center_x - 4.0, body.max.y - 0.5),
                Pos2::new(center_x + 4.0, body.max.y - 0.5),
                Pos2::new(center_x, body.max.y + HOVER_BUBBLE_TAIL),
            ],
            bubble_color,
            Stroke::NONE,
        ));
        painter.galley(
            body.min + Vec2::new(HOVER_BUBBLE_PAD, HOVER_BUBBLE_PAD),
            galley,
            Color32::WHITE,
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
        zoom_hold: bool,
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
            return;
        };

        if entry.tiled && !zoom_hold {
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

/// One annotation's cached /AP bitmap, mirroring macOS
/// `Annotation.cachedRenderResult` + `AnnotationLayer.contents`.
struct AnnotationAppearanceEntry {
    rgba: Option<Arc<Vec<u8>>>,
    width: usize,
    height: usize,
    content_offset: (f32, f32),
    image_size: (f32, f32),
    scale: f32,
    generation: u64,
    texture_key: u64,
    pending: Option<(
        oneshot::Receiver<Result<Option<arc_pdfium::AnnotationAppearance>, ActorError>>,
        RenderGuard,
        f32,
        u64,
    )>,
}

impl Default for AnnotationAppearanceEntry {
    fn default() -> Self {
        Self {
            rgba: None,
            width: 0,
            height: 0,
            content_offset: (0.0, 0.0),
            image_size: (0.0, 0.0),
            scale: 0.0,
            generation: 0,
            texture_key: 0,
            pending: None,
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
        zoom_hold: bool,
    ) {
        self.clock += 1;
        let tiled = needs_tiles(page_size, scale);
        let entry = self.pages.entry(page).or_default();
        entry.last_used = self.clock;

        // While a wheel zoom is running, keep the last settled raster and any
        // in-flight render job. `draw_page` stretches the existing picture to
        // the new rect; cancelling and re-requesting on every eased frame is
        // what makes zoom jitter and flash.
        if zoom_hold && entry.handle.is_some() {
            return;
        }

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

/// Shift a page rect by the negative `cropBoxOffset` (macOS
/// `Page.cropBoxOffset.reverse()`), so PDF coordinates rendered relative to
/// the CropBox align with the raster placed at `page_rect`.
fn crop_shifted_rect(page_rect: Rect, crop_offset: (f32, f32), scale: f32) -> Rect {
    page_rect.translate(Vec2::new(-crop_offset.0 * scale, crop_offset.1 * scale))
}

fn page_prefix_heights(page_sizes: &[arc_pdf_model::Size]) -> Vec<f64> {
    let mut prefix = Vec::with_capacity(page_sizes.len() + 1);
    prefix.push(0.0);
    for size in page_sizes {
        let last = *prefix.last().unwrap();
        prefix.push(last + size.height as f64);
    }
    prefix
}

/// Scroll offset that keeps the document point under `anchor_y_local` (a screen
/// y relative to the viewport top) still when zooming from `old_scale` to
/// `new_scale`.
///
/// Page content y is `sum_{i<page}(h_i * scale + gap) + local_y`, where `gap`
/// includes `PAGE_GAP_PT` plus egui's `item_spacing.y`. Only page heights
/// scale; the constant gaps do not. Multiplying the whole offset by
/// `new_scale / old_scale` also scales the gaps, drifting by
/// `page * gap * (1 - ratio)` — thousands of points in long documents, which
/// looks like the page scrolling while zooming.
fn anchored_scroll_offset(
    page_sizes: &[arc_pdf_model::Size],
    old_scroll: f32,
    anchor_y_local: f32,
    old_scale: f32,
    new_scale: f32,
    gap: f32,
) -> f32 {
    let old_scale = old_scale as f64;
    let new_scale = new_scale as f64;
    let gap = gap as f64;
    let target = (old_scroll as f64 + anchor_y_local as f64).max(0.0);
    let prefix = page_prefix_heights(page_sizes);
    let page_count = page_sizes.len().max(1);
    let mut prefix_height = 0.0_f64;
    let mut gap_total = 0.0_f64;
    let mut local = 0.0_f64;
    for index in 0..page_count {
        let top = prefix[index] * old_scale + index as f64 * gap;
        let next = prefix[index + 1] * old_scale + (index as f64 + 1.0) * gap;
        if target < next || index + 1 == page_count {
            prefix_height = prefix[index];
            gap_total = index as f64 * gap;
            local = (target - top).max(0.0);
            break;
        }
    }
    let ratio = new_scale / old_scale;
    let new_target = prefix_height * new_scale + gap_total + local * ratio;
    (new_target - anchor_y_local as f64).max(0.0) as f32
}

/// Convert a PDF bottom-left rect into top-left page coordinates (PDF points).
fn model_rect_to_egui(rect: arc_pdf_model::Rect) -> Rect {
    Rect::from_min_size(
        Pos2::new(rect.origin.x, rect.origin.y),
        Vec2::new(rect.size.width, rect.size.height),
    )
}

fn pdf_rect_to_top_left(rect: arc_pdf_model::Rect, page_height: f32) -> arc_pdf_model::Rect {
    arc_pdf_model::Rect::new(
        rect.origin.x,
        page_height - rect.origin.y - rect.size.height,
        rect.size.width,
        rect.size.height,
    )
}

fn contains_page_point(rect: arc_pdf_model::Rect, point: arc_pdf_model::Vec2) -> bool {
    point.x >= rect.origin.x
        && point.x <= rect.origin.x + rect.size.width
        && point.y >= rect.origin.y
        && point.y <= rect.origin.y + rect.size.height
}

fn changed_annotation_keys(
    old: &[AnnotationSnapshot],
    new: &[AnnotationSnapshot],
) -> Vec<(usize, usize)> {
    let old_by_key: HashMap<(usize, usize), &AnnotationSnapshot> = old
        .iter()
        .map(|annot| ((annot.page.0 as usize, annot.index), annot))
        .collect();
    let mut next_keys = HashSet::new();
    let mut changed = Vec::new();
    for annot in new {
        let key = (annot.page.0 as usize, annot.index);
        next_keys.insert(key);
        if old_by_key.get(&key).is_none_or(|previous| *previous != annot) {
            changed.push(key);
        }
    }
    for key in old_by_key.keys() {
        if !next_keys.contains(key) {
            changed.push(*key);
        }
    }
    changed
}

fn annotation_panel_style(subtype: AnnotationSubtype) -> crate::overlays::AnnotationPanelStyle {
    match subtype {
        AnnotationSubtype::Highlight
        | AnnotationSubtype::Underline
        | AnnotationSubtype::Squiggly
        | AnnotationSubtype::Strikeout => crate::overlays::AnnotationPanelStyle::Markup,
        AnnotationSubtype::Text => crate::overlays::AnnotationPanelStyle::Note,
        _ => crate::overlays::AnnotationPanelStyle::None,
    }
}

fn annotation_rect_at(
    annot: &AnnotationSnapshot,
    page_height: f32,
) -> arc_pdf_model::Rect {
    if annot.quads.is_empty() {
        return annot.rect;
    }
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for quad in &annot.quads {
        let xs = [quad[0], quad[2], quad[4], quad[6]];
        let ys = [quad[1], quad[3], quad[5], quad[7]];
        min_x = min_x.min(xs.iter().copied().fold(f32::INFINITY, f32::min));
        max_x = max_x.max(xs.iter().copied().fold(f32::NEG_INFINITY, f32::max));
        min_y = min_y.min(ys.iter().copied().fold(f32::INFINITY, f32::min));
        max_y = max_y.max(ys.iter().copied().fold(f32::NEG_INFINITY, f32::max));
    }
    pdf_rect_to_top_left(
        arc_pdf_model::Rect::new(min_x, min_y, max_x - min_x, max_y - min_y),
        page_height,
    )
}

/// Hit-test an annotation using its quad outlines when present (matching macOS
/// `Annotation.outlinePath`), falling back to `/Rect`.
fn annotation_hits(
    annot: &AnnotationSnapshot,
    page_height: f32,
    point: arc_pdf_model::Vec2,
) -> bool {
    if !annot.quads.is_empty() {
        return annot.quads.iter().any(|quad| {
            let xs = [quad[0], quad[2], quad[4], quad[6]];
            let ys = [quad[1], quad[3], quad[5], quad[7]];
            let min_x = xs.iter().copied().fold(f32::INFINITY, f32::min);
            let max_x = xs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            let min_y = ys.iter().copied().fold(f32::INFINITY, f32::min);
            let max_y = ys.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            let rect = arc_pdf_model::Rect::new(min_x, min_y, max_x - min_x, max_y - min_y);
            contains_page_point(pdf_rect_to_top_left(rect, page_height), point)
        });
    }
    // AnnotationSnapshot::rect is already top-left page coordinates, unlike
    // the PDF bottom-left quads above.
    contains_page_point(annot.rect, point)
}

/// Closed polyline approximating a rounded rectangle for dashed stroking.
fn rounded_rect_path(rect: Rect, radius: f32) -> Vec<Pos2> {
    let r = radius.min(rect.width() * 0.5).min(rect.height() * 0.5);
    if r <= 0.0 {
        return vec![
            rect.min,
            Pos2::new(rect.max.x, rect.min.y),
            rect.max,
            Pos2::new(rect.min.x, rect.max.y),
            rect.min,
        ];
    }
    let corner = |center: Pos2, start_angle: f32| -> Vec<Pos2> {
        (0..=4)
            .map(|step| {
                let angle = start_angle + (std::f32::consts::FRAC_PI_2 * step as f32 / 4.0);
                Pos2::new(
                    center.x + r * angle.cos(),
                    center.y + r * angle.sin(),
                )
            })
            .collect()
    };
    let mut points = Vec::with_capacity(24);
    points.extend(corner(
        Pos2::new(rect.max.x - r, rect.min.y + r),
        -std::f32::consts::FRAC_PI_2,
    ));
    points.extend(corner(
        Pos2::new(rect.max.x - r, rect.max.y - r),
        0.0,
    ));
    points.extend(corner(
        Pos2::new(rect.min.x + r, rect.max.y - r),
        std::f32::consts::FRAC_PI_2,
    ));
    points.extend(corner(
        Pos2::new(rect.min.x + r, rect.min.y + r),
        std::f32::consts::PI,
    ));
    points.push(points[0]);
    points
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

/// Screen rect of an annotation `/AP` bitmap, mirroring macOS
/// `AnnotationLayer.applyRenderResult` across PDF's y-up → egui's y-down flip.
/// `rect` is the annotation `/Rect` in top-left page coordinates (as stored in
/// `AnnotationSnapshot`); `content_offset` and `image_size` come from
/// `AnnotationRenderer` in PDF's bottom-left space.
fn annotation_appearance_rect(
    rect: arc_pdf_model::Rect,
    content_offset: (f32, f32),
    image_size: (f32, f32),
    view_rect: Rect,
    scale: f32,
) -> Rect {
    let top_left = arc_pdf_model::Rect::new(
        rect.origin.x + content_offset.0,
        rect.origin.y + rect.size.height - content_offset.1 - image_size.1,
        image_size.0,
        image_size.1,
    );
    page_view_rect(top_left, view_rect, scale)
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

fn raster_to_rgba_bytes(raster: &Raster) -> Vec<u8> {
    let stride = raster.stride.unsigned_abs() as usize;
    let row_bytes = raster.width.saturating_mul(4);
    let mut rgba = Vec::with_capacity(row_bytes.saturating_mul(raster.height));
    for y in 0..raster.height {
        let start = y.saturating_mul(stride);
        let end = start.saturating_add(row_bytes).min(raster.pixels.len());
        if start >= end {
            rgba.resize(rgba.len() + row_bytes, 0);
            continue;
        }
        // PDFium renders into FPDFBitmap_BGRA; the wgpu texture expects RGBA.
        for bgra in raster.pixels[start..end].chunks_exact(4) {
            rgba.extend_from_slice(&[bgra[2], bgra[1], bgra[0], bgra[3]]);
        }
    }
    rgba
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
    fn page_layout_gap_stays_uniform_when_offscreen_pages_are_culled() {
        // The gap advance must happen before the clip check: otherwise culled
        // pages advance only by egui's item_spacing (4pt) while visible pages
        // advance by item_spacing + PAGE_GAP_PT (12pt), so page positions shift
        // as pages enter the viewport.
        let ctx = egui::Context::default();
        let mut content = 0.0;
        let full = ctx.run_ui(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let out = crate::scrollbar::ArcScrollArea::both()
                    .id_salt("gap_probe")
                    .auto_shrink([false, false])
                    .vertical_scroll_offset(2000.0)
                    .show_output(ui, |ui| {
                        let row_width = ui.available_width();
                        for _ in 0..5 {
                            let page_size = egui::Vec2::new(595.92 * 2.0, 842.88 * 2.0);
                            let top_left = ui.cursor().min
                                + egui::Vec2::new(((row_width - page_size.x) * 0.5).max(0.0), 0.0);
                            let rect = egui::Rect::from_min_size(top_left, page_size);
                            ui.allocate_rect(rect, egui::Sense::click_and_drag());
                            ui.add_space(PAGE_GAP_PT);
                            if !ui.clip_rect().intersects(rect) {
                                continue;
                            }
                        }
                    });
                content = out.content_size.y;
            });
        });
        let mut delta = full.textures_delta;
        delta.set.clear();
        delta.free.clear();
        drop(delta);
        let gap = PAGE_GAP_PT + ctx.options(|o| o.dark_style.spacing.item_spacing.y);
        assert!((content - 5.0 * (842.88 * 2.0 + gap)).abs() < 1.0, "content={content}");
    }

    #[test]
    fn wheel_zoom_ease_pays_a_notch_over_several_frames() {
        let mut ease = WheelZoomEase::default();
        let anchor = Pos2::new(400.0, 300.0);
        // One 1.2214x notch (exp(0.005 * 40 * 1)), fed on frame 0 with dt=0.016.
        ease.feed(1.221_402_758_f64.ln().exp(), anchor, 1.0, 0.016);
        let mut factor = 1.0_f64;
        let mut payments = 0;
        for frame in 0..40 {
            let now = 1.0 + frame as f64 * 0.016;
            if let Some((f, at)) = ease.step(now) {
                assert_eq!(at, anchor);
                factor *= f;
                payments += 1;
            }
        }
        assert!(payments > 5, "ease should span multiple frames, got {payments}");
        assert!((factor - 1.221_402_758).abs() < 1e-6, "factor={factor}");
        assert!(!ease.owes());
    }

    #[test]
    fn reading_position_roundtrips_with_restore_layout() {
        let gap = (PAGE_GAP_PT + DEFAULT_ITEM_SPACING_Y) as f64;
        let scale = 2.5109_f64;
        let page = 777usize;
        let local_pt = 321.5_f64;
        let scroll = page as f64 * (842.88 * scale + gap) + local_pt * scale;

        let mut y = scroll;
        let mut found = None;
        for p in 0..1411usize {
            let height = 842.88 * scale;
            if y < height + gap * 0.5 {
                found = Some((p, (y.max(0.0) / scale).min(842.88)));
                break;
            }
            y -= height + gap;
        }
        let (found_page, found_offset) = found.expect("page found");
        assert_eq!(found_page, page);
        assert!((found_offset - local_pt).abs() < 0.01, "offset={found_offset}");
    }

    #[test]
    fn wheel_zoom_ease_caps_bursts_and_single_frame_steps() {
        let mut ease = WheelZoomEase::default();
        let anchor = Pos2::new(400.0, 300.0);
        // A 6.4-line wheel event in one frame -> exp(0.005 * 40 * 6.4) ≈ 3.6x.
        ease.feed(3.6_f64, anchor, 1.0, 0.016);
        assert!(ease.owed <= WheelZoomEase::MAX_OWED + 1e-9);
        for frame in 0..40 {
            let now = 1.0 + frame as f64 * 0.016;
            if let Some((factor, _)) = ease.step(now) {
                assert!(
                    factor <= WheelZoomEase::MAX_STEP.exp() + 1e-9,
                    "single frame zoom factor too large: {factor}"
                );
            }
        }
        assert!(!ease.owes());
    }

    #[test]
    fn anchored_scroll_offset_keeps_document_point_still_across_gaps() {
        // 1500 uniform pages, deep in the document where the constant gaps
        // used to drift by page * gap * (1 - ratio).
        let sizes = vec![arc_pdf_model::Size::new(612.0, 792.0); 1500];
        let gap = PAGE_GAP_PT + 4.0;
        let old_scale = 7.79590_f32;
        let new_scale = old_scale * 0.8;
        let anchor_y = 474.54;
        let page = 1300usize;
        let local_pt = 321.5;
        let old_scroll = page as f32 * (792.0 * old_scale + gap) + local_pt * old_scale - anchor_y;

        let new_scroll =
            anchored_scroll_offset(&sizes, old_scroll, anchor_y, old_scale, new_scale, gap);
        let expected = page as f32 * (792.0 * new_scale + gap) + local_pt * new_scale - anchor_y;
        assert!(
            (new_scroll - expected).abs() < 0.05,
            "new_scroll={new_scroll} expected={expected}"
        );
        // The naive ratio formula drifts by ~3120 points here.
        let naive = (old_scroll + anchor_y) * (new_scale / old_scale) - anchor_y;
        assert!((naive - expected).abs() > 1000.0);
    }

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
    fn crop_box_offset_shifts_annotation_and_hit_test_consistently() {
        let page_rect = Rect::from_min_size(Pos2::new(100.0, 50.0), Vec2::new(600.0, 800.0));
        let scale = 2.0;
        let crop = (20.0, 10.0);
        let view_rect = crop_shifted_rect(page_rect, crop, scale);
        // PDF-space point (40, 700) on a 792pt page -> top-left (40, 92).
        let pdf_point = arc_pdf_model::Vec2::new(40.0, 700.0);
        let page_size = Vec2::new(612.0, 792.0);
        let screen = page_to_view(pdf_point, view_rect, page_size, scale);
        // Screen -> PDF-space point must round-trip (used by text/annotation hit tests).
        let back = screen_to_page_point(screen, view_rect, scale);
        assert!((back.x - pdf_point.x).abs() < 1e-3);
        assert!((back.y - (page_size.y - pdf_point.y)).abs() < 1e-3);
        // CropBox offset shifts by (-dx, +dy) in top-left screen space.
        assert!((screen.x - (100.0 + (40.0 - 20.0) * scale)).abs() < 1e-3);
        assert!((screen.y - (50.0 + (92.0 + 10.0) * scale)).abs() < 1e-3);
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
        ) -> CursorIcon {
            let mut input = RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            input.events = events;
            let mut output = ctx.run_ui(input, |ui| {
                reader.draw(ui, actor, path);
            });
            let cursor_icon = output.platform_output.cursor_icon;
            output.textures_delta.clear();
            cursor_icon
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
        let press_cursor = frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![Event::PointerMoved(press), press_event(press, true)],
        );
        assert_eq!(press_cursor, CursorIcon::Text);
        let drag_cursor = frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![Event::PointerMoved(release)],
        );
        assert_eq!(drag_cursor, CursorIcon::Text);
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
        let selection = reader.selection.selection.as_ref().expect("selection rects");
        let boxes: Vec<Rect> = selection
            .rects
            .iter()
            .map(|rect| page_view_rect(*rect, page_rect, scale))
            .collect();
        assert!(
            boxes.iter().any(|b| b.contains(press)),
            "selection highlight must cover the press point: boxes={boxes:?} press={press:?}"
        );

        let panel_before = reader.overlays.panel_rect().expect("markup panel open");
        reader.pending_restore = Some((0, 20.0));
        frame(&mut reader, &actor, &ctx, path, screen, Vec::new());
        let panel = reader.overlays.panel_rect().expect("markup panel stays open");
        assert!(
            (panel.min.y - (panel_before.min.y - 20.0 * scale)).abs() < 2.0,
            "panel should follow the selection while scrolling: before={panel_before:?} after={panel:?}"
        );
        assert!(reader.overlays.covers(panel.center()));
        let icon = Pos2::new(panel.min.x + 8.0 + 15.0, panel.center().y);
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![Event::PointerMoved(icon)],
        );
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![press_event(icon, true)],
        );
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![press_event(icon, false)],
        );
        let mut created = false;
        let mut changed = false;
        for _ in 0..40 {
            let rx = actor.annotations();
            if let Ok(Ok(annotations)) = futures::executor::block_on(rx) {
                if annotations
                    .iter()
                    .any(|annot| annot.subtype == AnnotationSubtype::Highlight)
                {
                    created = true;
                }
            }
            if created && reader.annotations_changed {
                changed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            frame(&mut reader, &actor, &ctx, path, screen, Vec::new());
        }
        assert!(created, "clicking highlight should create a highlight annotation");
        assert!(
            changed,
            "highlight creation must mark the annotation list for refresh"
        );
    }

    #[test]
    fn markup_tool_highlight_sets_annotations_changed_and_uses_markup_color() {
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
        let color = (0.2, 0.4, 0.8);
        reader.set_markup_style(crate::workmode_toolbar::MarkupTool::Highlight, color, 2.0);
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
        let scale = page_rect.width() / reader.info.page_sizes[0].width.max(1.0);
        let to_screen = |x: f32, y: f32| {
            Pos2::new(
                page_rect.min.x + x * scale,
                page_rect.min.y + y * scale,
            )
        };
        let press_at = to_screen(
            quad.origin.x + 2.0,
            quad.origin.y + quad.size.height * 0.5,
        );
        let release_at = to_screen(
            quad.origin.x + quad.size.width - 2.0,
            quad.origin.y + quad.size.height * 0.5,
        );
        let press = |pos: Pos2, pressed: bool| Event::PointerButton {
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
            vec![Event::PointerMoved(press_at), press(press_at, true)],
        );
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![Event::PointerMoved(release_at)],
        );
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![press(release_at, false)],
        );
        for _ in 0..240 {
            if reader.annotations_changed {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            frame(&mut reader, &actor, &ctx, path, screen, Vec::new());
        }
        assert!(
            reader.annotations_changed,
            "markup tool highlight creation must refresh the annotation list"
        );
        let annotations = futures::executor::block_on(actor.annotations())
            .expect("annotations")
            .expect("ok");
        let highlight = annotations
            .iter()
            .find(|annot| annot.subtype == AnnotationSubtype::Highlight)
            .expect("highlight created");
        let actual = [highlight.color.0, highlight.color.1, highlight.color.2];
        let expected = [color.0, color.1, color.2];
        for (actual, expected) in actual.into_iter().zip(expected) {
            assert!(
                (actual - expected).abs() < 1.0 / 255.0 + 1e-3,
                "highlight must use markup_color: {:?} != {:?}",
                highlight.color,
                color
            );
        }
    }

    #[test]
    fn cancel_gesture_clears_transient_state_and_is_idempotent() {
        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/smoke.pdf");
        let actor = PdfiumActor::spawn_thread();
        let info = futures::executor::block_on(actor.open(&fixture))
            .expect("actor open")
            .expect("document info");
        let mut reader = ReaderState::new(info, &actor, TextureFormat::Rgba8Unorm);
        reader.markup_draft = Some((0, vec![arc_pdf_model::Vec2::new(1.0, 1.0)]));
        reader.pending_markup_click = Some((0, 0, Pos2::new(10.0, 10.0)));
        reader.fillsign_prompt = Some((
            0,
            arc_pdf_model::Vec2::new(0.0, 0.0),
            arc_pdf_model::FillSignTool::Text,
            "x".into(),
        ));
        reader.selection.anchor = Some(PagePoint {
            page: 0,
            x: 1.0,
            y: 2.0,
        });
        reader.selection.committed = true;
        reader
            .overlays
            .open_context(Pos2::new(20.0, 20.0), "text".into(), fixture.clone());
        reader
            .objects
            .begin_form_editor(PageId(0), arc_pdf_model::Vec2::new(0.0, 0.0), "v".into());
        assert!(reader.cancel_gesture());
        assert!(reader.markup_draft.is_none());
        assert!(reader.pending_markup_click.is_none());
        assert!(reader.fillsign_prompt.is_none());
        assert!(reader.selection.anchor.is_none());
        assert!(!reader.selection.committed);
        assert!(reader.objects.form_field().is_none());
        assert!(!reader.overlays.covers(Pos2::new(30.0, 30.0)));
        assert!(!reader.cancel_gesture());
    }

    #[test]
    fn clicking_existing_annotation_selects_it_without_text_selection() {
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
        let edit = arc_pdf_worker::MarkupEdit {
            page: PageId(0),
            style: arc_pdf_model::MarkupStyle {
                subtype: arc_pdf_model::MarkupSubtype::Highlight,
                color: (0.98, 0.82, 0.25),
            },
            quads: vec![arc_pdf_model::Rect::new(36.55, 35.16, 15.52, 6.97)],
        };
        futures::executor::block_on(actor.create_markup(edit))
            .expect("create_markup")
            .expect("index");
        reader.refresh_hit_data(&actor);
        for _ in 0..240 {
            if !reader.annotations.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            frame(&mut reader, &actor, &ctx, path, screen, Vec::new());
        }
        let annot = reader.annotations.first().expect("annotation loaded").clone();
        let (_, page_rect) = *reader
            .visible_page_rects
            .iter()
            .find(|(page, _)| *page == 0)
            .expect("page 0 visible");
        let scale = reader.current_scale();
        let hit = Pos2::new(
            page_rect.min.x + (annot.rect.origin.x + 2.0) * scale,
            page_rect.min.y + (annot.rect.origin.y + 2.0) * scale,
        );
        let press = |pos: Pos2, pressed: bool| Event::PointerButton {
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
            vec![Event::PointerMoved(hit), press(hit, true)],
        );
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![press(hit, false)],
        );
        assert_eq!(
            reader.overlays.selected_annotation(),
            Some((0, annot.index))
        );
        assert_eq!(
            reader.overlays.annotation_style(),
            Some(crate::overlays::AnnotationPanelStyle::Markup)
        );
        assert!(
            reader.selection.anchor.is_none(),
            "annotation click must not start text selection"
        );

        let markup_rect = reader
            .overlays
            .annotation_panel_rect()
            .expect("markup toolbar rect");
        let squiggly_icon = Pos2::new(
            markup_rect.min.x + 8.0 + 2.0 * (30.0 + 2.0) + 15.0,
            markup_rect.min.y + 20.0,
        );
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![Event::PointerMoved(squiggly_icon), press(squiggly_icon, true)],
        );
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![press(squiggly_icon, false)],
        );
        let mut converted = false;
        for _ in 0..240 {
            let rx = actor.annotations();
            if let Ok(Ok(annotations)) = futures::executor::block_on(rx) {
                if annotations
                    .iter()
                    .any(|a| a.subtype == AnnotationSubtype::Squiggly)
                {
                    converted = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
            frame(&mut reader, &actor, &ctx, path, screen, Vec::new());
        }
        assert!(converted, "markup tool should convert highlight to squiggly");

        let note_edit = arc_pdf_model::AnnotationEdit {
            page: PageId(0),
            kind: arc_pdf_model::AnnotationKind::TextNote,
            rect: arc_pdf_model::Rect::new(120.0, 100.0, 20.0, 20.0),
            points: Vec::new(),
            color: (1.0, 0.84, 0.0),
            opacity: 1.0,
            line_width: 1.0,
            contents: "Remember".to_owned(),
        };
        futures::executor::block_on(actor.create_annotation(note_edit))
            .expect("create_annotation")
            .expect("index");
        reader.refresh_hit_data(&actor);
        for _ in 0..240 {
            if reader
                .annotations
                .iter()
                .any(|a| a.subtype == AnnotationSubtype::Text)
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            frame(&mut reader, &actor, &ctx, path, screen, Vec::new());
        }
        let note = reader
            .annotations
            .iter()
            .find(|a| a.subtype == AnnotationSubtype::Text)
            .expect("text note loaded")
            .clone();
        let note_hit = Pos2::new(
            page_rect.min.x + (note.rect.origin.x + 10.0) * scale,
            page_rect.min.y + (note.rect.origin.y + 10.0) * scale,
        );
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![Event::PointerMoved(note_hit), press(note_hit, true)],
        );
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![press(note_hit, false)],
        );
        assert_eq!(
            reader.overlays.selected_annotation(),
            Some((0, note.index))
        );
        assert_eq!(
            reader.overlays.annotation_style(),
            Some(crate::overlays::AnnotationPanelStyle::Note)
        );

        let empty = Pos2::new(page_rect.min.x + 400.0, page_rect.min.y + 400.0);
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![Event::PointerMoved(empty), press(empty, true)],
        );
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![press(empty, false)],
        );
        assert_eq!(
            reader.overlays.selected_annotation(),
            None,
            "click outside dismisses annotation panel"
        );
    }

    #[test]
    fn annotation_change_diff_only_invalidates_changed_layers() {
        let snapshot = |index: usize, x: f32| AnnotationSnapshot {
            page: PageId(0),
            index,
            subtype: AnnotationSubtype::Ink,
            rect: arc_pdf_model::Rect::new(x, 100.0, 40.0, 20.0),
            title: String::new(),
            contents: String::new(),
            pdf_date: String::new(),
            markup_text: String::new(),
            color: (1.0, 0.0, 0.0),
            alpha: 1.0,
            fill_color: None,
            fill_alpha: 1.0,
            border_width: 2.0,
            name: String::new(),
            date_format: String::new(),
            quads: Vec::new(),
            shape_type: String::new(),
            resolved_shape_type: String::new(),
            blend_mode: "Normal".to_owned(),
        };
        let first = snapshot(0, 100.0);
        let second = snapshot(1, 200.0);
        let old = vec![first.clone(), second.clone()];

        assert!(changed_annotation_keys(&old, &old).is_empty());
        assert_eq!(
            changed_annotation_keys(&old, &[snapshot(0, 110.0), second.clone()]),
            vec![(0, 0)]
        );
        assert_eq!(
            changed_annotation_keys(&old, &[first.clone()]),
            vec![(0, 1)]
        );

        let actor = PdfiumActor::spawn_thread();
        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/smoke.pdf");
        let info = futures::executor::block_on(actor.open(&fixture))
            .expect("actor open")
            .expect("document info");
        let mut reader = ReaderState::new(info, &actor, TextureFormat::Rgba8Unorm);
        for index in 0..2 {
            reader.vector_geometry.insert(
                (0, index),
                AnnotationVectorSnapshot {
                    subtype: AnnotationSubtype::Ink,
                    rect: arc_pdf_model::Rect::new(index as f32 * 10.0, 0.0, 5.0, 5.0),
                    geometry: VectorGeometry::Empty,
                },
            );
        }
        reader.invalidate_annotation_layer((0, 0));
        assert!(reader.vector_geometry.contains_key(&(0, 0)));
        assert!(reader.vector_dirty.contains(&(0, 0)));
        assert!(reader.vector_geometry.contains_key(&(0, 1)));
        assert!(!reader.vector_dirty.contains(&(0, 1)));
    }

    #[test]
    fn clicking_ink_annotation_shows_selection_without_markup_panel() {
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
        let ink_edit = arc_pdf_model::AnnotationEdit {
            page: PageId(0),
            kind: arc_pdf_model::AnnotationKind::Ink,
            rect: arc_pdf_model::Rect::new(100.0, 100.0, 40.0, 20.0),
            points: vec![
                arc_pdf_model::Vec2::new(102.0, 110.0),
                arc_pdf_model::Vec2::new(138.0, 110.0),
            ],
            color: (0.1, 0.1, 0.9),
            opacity: 1.0,
            line_width: 2.0,
            contents: String::new(),
        };
        futures::executor::block_on(actor.create_annotation(ink_edit))
            .expect("create_annotation")
            .expect("index");
        reader.refresh_hit_data(&actor);
        for _ in 0..240 {
            if reader
                .annotations
                .iter()
                .any(|a| a.subtype == AnnotationSubtype::Ink)
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            frame(&mut reader, &actor, &ctx, path, screen, Vec::new());
        }
        let ink = reader
            .annotations
            .iter()
            .find(|a| a.subtype == AnnotationSubtype::Ink)
            .expect("ink annotation loaded")
            .clone();
        for _ in 0..240 {
            if reader.vector_geometry.contains_key(&(0, ink.index)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            frame(&mut reader, &actor, &ctx, path, screen, Vec::new());
        }
        let geometry = reader
            .vector_geometry
            .get(&(0, ink.index))
            .expect("ink vector geometry");
        match &geometry.geometry {
            VectorGeometry::Ink { stroke, .. } => {
                assert!(stroke.is_some_and(|rgb| rgb.b > 0.8), "ink stroke keeps color");
            }
            _ => panic!("ink must use native vector geometry"),
        }
        let (_, page_rect) = *reader
            .visible_page_rects
            .iter()
            .find(|(page, _)| *page == 0)
            .expect("page 0 visible");
        let scale = reader.current_scale();
        let center = Pos2::new(
            page_rect.min.x + (ink.rect.origin.x + ink.rect.size.width * 0.5) * scale,
            page_rect.min.y + (ink.rect.origin.y + ink.rect.size.height * 0.5) * scale,
        );
        let press = |pos: Pos2, pressed: bool| Event::PointerButton {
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
            vec![Event::PointerMoved(center), press(center, true)],
        );
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![press(center, false)],
        );
        assert_eq!(reader.overlays.selected_annotation(), Some((0, ink.index)));
        assert_eq!(
            reader.overlays.annotation_style(),
            Some(crate::overlays::AnnotationPanelStyle::None)
        );
        assert_eq!(reader.overlays.annotation_panel_rect(), None);

        let drag_to = center + Vec2::new(30.0, 15.0);
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![Event::PointerMoved(center), press(center, true)],
        );
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![Event::PointerMoved(drag_to)],
        );
        let drag_delta = reader
            .ink_drag
            .map(|(_, _, _, delta)| delta)
            .expect("ink drag active");
        assert!((drag_delta.x - 30.0 / scale).abs() < 0.01);
        assert!((drag_delta.y - 15.0 / scale).abs() < 0.01);
        let unchanged = futures::executor::block_on(actor.annotations())
            .expect("annotations")
            .expect("ok")
            .into_iter()
            .find(|a| a.subtype == AnnotationSubtype::Ink)
            .expect("ink");
        assert_eq!(unchanged.rect, ink.rect, "drag preview must not write PDFium");

        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![press(drag_to, false)],
        );
        let released_geometry = reader
            .vector_geometry
            .get(&(0, ink.index))
            .expect("ink geometry after release");
        match &released_geometry.geometry {
            VectorGeometry::Ink { strokes, .. } => {
                let first = strokes[0][0];
                assert!(
                    (first.x - (102.0 + 30.0 / scale)).abs() < 0.5,
                    "vector layer must already sit at B on release frame"
                );
            }
            _ => panic!("ink must stay vector after release"),
        }
        let mut committed = None;
        for _ in 0..240 {
            let annotations = futures::executor::block_on(actor.annotations())
                .expect("annotations")
                .expect("ok");
            if let Some(moved) = annotations
                .iter()
                .find(|a| a.subtype == AnnotationSubtype::Ink)
                .filter(|a| (a.rect.origin.x - ink.rect.origin.x - 30.0 / scale).abs() < 0.5)
            {
                committed = Some(moved.rect);
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(committed.is_some(), "release commits ink move once");
        let committed_rect = committed.expect("committed rect");
        assert!(
            reader.annotations_changed,
            "ink move release must refresh the annotation list"
        );

        reader.annotations_changed = false;
        let moved_center = Pos2::new(
            page_rect.min.x + (committed_rect.origin.x + committed_rect.size.width * 0.5) * scale,
            page_rect.min.y + (committed_rect.origin.y + committed_rect.size.height * 0.5) * scale,
        );
        let cancel_to = moved_center + Vec2::new(20.0, 10.0);
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![Event::PointerMoved(moved_center), press(moved_center, true)],
        );
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![Event::PointerMoved(cancel_to)],
        );
        assert!(reader.ink_drag.is_some());
        assert!(reader.cancel_gesture());
        assert!(reader.ink_drag.is_none());
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![press(cancel_to, false)],
        );
        let after_cancel = futures::executor::block_on(actor.annotations())
            .expect("annotations")
            .expect("ok")
            .into_iter()
            .find(|a| a.subtype == AnnotationSubtype::Ink)
            .expect("ink");
        assert_eq!(
            after_cancel.rect, committed_rect,
            "cancelled ink drag must not commit a second move"
        );
        assert!(!reader.annotations_changed);
    }

    #[test]
    fn clicking_link_emits_navigation_without_text_selection() {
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
            let mut output = ctx.run_ui(input, |ui| reader.draw(ui, actor, path));
            output.textures_delta.clear();
        }

        frame(&mut reader, &actor, &ctx, path, screen, Vec::new());
        let (_, page_rect) = *reader
            .visible_page_rects
            .iter()
            .find(|(page, _)| *page == 0)
            .expect("page 0 visible");
        let page_size = reader.info.page_sizes[0];
        let scale = page_rect.width() / page_size.width.max(1.0);
        // Link covering PDF point (100, 680) -> top-left (100, 40).
        let pdf_rect = arc_pdf_model::Rect::new(90.0, 670.0, 40.0, 20.0);
        reader.links = vec![LinkSnapshot {
            page: PageId(0),
            rect: pdf_rect,
            target: arc_pdfium::LinkTarget::Destination { page: 0, y: 600.0 },
        }];
        let click = Pos2::new(page_rect.min.x + 100.0 * scale, page_rect.min.y + 40.0 * scale);
        let button = |pos: Pos2, pressed: bool| Event::PointerButton {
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
            vec![Event::PointerMoved(click), button(click, true)],
        );
        frame(
            &mut reader,
            &actor,
            &ctx,
            path,
            screen,
            vec![button(click, false)],
        );
        assert_eq!(
            reader.pending_overlay_action,
            Some(crate::overlays::OverlayAction::GoToDestination { page: 0, y: 600.0 })
        );
        assert!(reader.selection.selection.is_none(), "link click must not select text");
    }

    fn hover_test_annotation(
        subtype: AnnotationSubtype,
        rect: arc_pdf_model::Rect,
    ) -> AnnotationSnapshot {
        AnnotationSnapshot {
            page: PageId(0),
            index: 0,
            subtype,
            rect,
            title: String::new(),
            contents: "note".into(),
            pdf_date: String::new(),
            markup_text: String::new(),
            color: (1.0, 0.8, 0.0),
            alpha: 1.0,
            fill_color: None,
            fill_alpha: 0.0,
            border_width: 1.0,
            name: String::new(),
            date_format: String::new(),
            quads: Vec::new(),
            shape_type: String::new(),
            resolved_shape_type: String::new(),
            blend_mode: String::new(),
        }
    }

    #[test]
    fn hover_priority_links_then_annotations_then_text() {
        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/smoke.pdf");
        let actor = PdfiumActor::spawn_thread();
        let info = futures::executor::block_on(actor.open(&fixture))
            .expect("actor open")
            .expect("document info");
        let mut reader = ReaderState::new(info, &actor, TextureFormat::Rgba8Unorm);
        let height = reader.info.page_sizes[0].height;
        // AnnotationSnapshot::rect is top-left page coords; LinkSnapshot::rect
        // is PDF bottom-left coords (top-left 10..20, 10..20).
        let annot_rect = arc_pdf_model::Rect::new(10.0, 10.0, 20.0, 20.0);
        let link_rect = arc_pdf_model::Rect::new(10.0, height - 20.0, 10.0, 10.0);
        reader.links = vec![LinkSnapshot {
            page: PageId(0),
            rect: link_rect,
            target: arc_pdfium::LinkTarget::Uri("https://example.com".into()),
        }];
        reader.annotations = vec![hover_test_annotation(AnnotationSubtype::Text, annot_rect)];

        // Links win over annotations and text, with a pointing hand and no card.
        reader.update_hover_cursor(&actor, 0, arc_pdf_model::Vec2::new(15.0, 15.0));
        assert_eq!(reader.cached_element, HoverElement::Link);
        assert_eq!(reader.hover_cursor_icon(), CursorIcon::PointingHand);

        // Move away from the link cell, into the annotation rect: grab + card.
        reader.update_hover_cursor(&actor, 0, arc_pdf_model::Vec2::new(25.0, 25.0));
        assert_eq!(
            match &reader.cached_element {
                HoverElement::Annotation(hover) => Some(hover.subtype),
                _ => None,
            },
            Some(AnnotationSubtype::Text)
        );
        assert_eq!(reader.hover_cursor_icon(), CursorIcon::Grab);

        // Vertically mirrored point must not hit the top-left annotation rect.
        reader.clear_hover_state();
        reader.update_hover_cursor(&actor, 0, arc_pdf_model::Vec2::new(25.0, height - 25.0));
        assert_eq!(reader.cached_element, HoverElement::None);

        // Highlight markup keeps the arrow while still showing the hover card.
        let mut highlight = hover_test_annotation(AnnotationSubtype::Highlight, annot_rect);
        highlight.quads = vec![[
            10.0,
            height - 10.0,
            30.0,
            height - 10.0,
            10.0,
            height - 30.0,
            30.0,
            height - 30.0,
        ]];
        reader.annotations = vec![highlight];
        reader.clear_hover_state();
        reader.update_hover_cursor(&actor, 0, arc_pdf_model::Vec2::new(25.0, 25.0));
        assert!(matches!(
            &reader.cached_element,
            HoverElement::Annotation(hover) if hover.shows_outline()
        ));
        assert_eq!(reader.hover_cursor_icon(), CursorIcon::Default);

        // Outside all link/annotation geometry falls back to text/arrow.
        reader.clear_hover_state();
        reader.links.clear();
        reader.annotations.clear();
        reader.update_hover_cursor(&actor, 0, arc_pdf_model::Vec2::new(100.0, 100.0));
        assert_eq!(reader.cached_element, HoverElement::None);
        // Async text hit result populates HoverElement::Text.
        assert_eq!(reader.resolve_cached_element(true), HoverElement::Text);
    }

    #[test]
    fn hover_cursor_does_not_flash_when_moving_across_text_cells() {
        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/smoke.pdf");
        let actor = PdfiumActor::spawn_thread();
        let info = futures::executor::block_on(actor.open(&fixture))
            .expect("actor open")
            .expect("document info");
        let mut reader = ReaderState::new(info, &actor, TextureFormat::Rgba8Unorm);
        reader.cached_element = HoverElement::Text;
        reader.last_hover_point = Some((0, 4, 4));
        reader.cached_element_point =
            Some((0, arc_pdf_model::Vec2::new(36.0, 36.0)));

        // Moving into the next cell starts a fresh async text hit test; the
        // IBeam must stay visible until that result arrives instead of
        // flashing back to the arrow for a frame.
        reader.update_hover_cursor(&actor, 0, arc_pdf_model::Vec2::new(44.0, 36.0));
        assert_eq!(reader.cached_element, HoverElement::Text);
        assert_eq!(reader.hover_cursor_icon(), CursorIcon::Text);
        assert!(reader.hover_pending.is_some());
    }

    #[test]
    fn annotation_appearance_rect_flips_content_offset_for_top_left_space() {
        let view = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(612.0, 792.0));
        let rect = arc_pdf_model::Rect::new(100.0, 200.0, 50.0, 20.0);
        let scale = 2.0;

        // Local /AP bbox padded symmetrically by 1.5pt (macOS `pad = 1.5`).
        let padded = annotation_appearance_rect(
            rect,
            (-1.5, -1.5),
            (53.0, 23.0),
            view,
            scale,
        );
        assert!((padded.min.x - (10.0 + 98.5 * scale)).abs() < 1e-4);
        assert!((padded.min.y - (20.0 + 198.5 * scale)).abs() < 1e-4);
        assert!((padded.width() - 53.0 * scale).abs() < 1e-4);
        assert!((padded.height() - 23.0 * scale).abs() < 1e-4);

        // Absolute /AP bbox shifted downward in PDF y-up space: /AP bottom is
        // 150pt below /Rect bottom, /AP height 200pt, so /AP top is 30pt above
        // /Rect top (top-left y = 200 - 30 = 170), not `200 + (-150)`.
        let absolute = annotation_appearance_rect(
            rect,
            (0.0, -150.0),
            (60.0, 200.0),
            view,
            scale,
        );
        assert!((absolute.min.x - (10.0 + 100.0 * scale)).abs() < 1e-4);
        assert!((absolute.min.y - (20.0 + 170.0 * scale)).abs() < 1e-4);
        assert!((absolute.width() - 60.0 * scale).abs() < 1e-4);
        assert!((absolute.height() - 200.0 * scale).abs() < 1e-4);
    }

    struct P1Harness {
        reader: ReaderState,
        actor: PdfiumActor,
        ctx: Context,
        screen: Rect,
        path: std::path::PathBuf,
    }

    impl P1Harness {
        fn new() -> Self {
            Self::open("smoke.pdf")
        }

        fn open(fixture: &str) -> Self {
            let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures")
                .join(fixture);
            let actor = PdfiumActor::spawn_thread();
            let info = futures::executor::block_on(actor.open(&fixture))
                .expect("actor open")
                .expect("document info");
            let reader = ReaderState::new(info, &actor, TextureFormat::Rgba8Unorm);
            let ctx = Context::default();
            let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 900.0));
            let mut harness = Self {
                reader,
                actor,
                ctx,
                screen,
                path: fixture,
            };
            harness.frame(Vec::new());
            for _ in 0..120 {
                let ready = harness.reader.annotations_pending.is_none()
                    && harness.reader.links_pending.is_empty()
                    && harness.reader.crop_offset_pending.is_empty()
                    && harness.reader.text_index_pending.is_empty()
                    && harness.reader.form_index_pending.is_empty();
                if ready {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
                harness.frame(Vec::new());
            }
            harness.frame(Vec::new());
            harness
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> CursorIcon {
            self.frame_with_time(events, None)
        }

        fn frame_with_time(
            &mut self,
            events: Vec<egui::Event>,
            time: Option<f64>,
        ) -> CursorIcon {
            let mut input = egui::RawInput {
                screen_rect: Some(self.screen),
                time,
                ..Default::default()
            };
            input.events = events;
            let actor = &self.actor;
            let path = self.path.as_path();
            let reader = &mut self.reader;
            let mut output = self.ctx.run_ui(input, |ui| {
                reader.draw(ui, actor, path);
            });
            let icon = output.platform_output.cursor_icon;
            output.textures_delta.clear();
            icon
        }

        fn page_rect(&self, page: usize) -> Rect {
            *self
                .reader
                .visible_page_rects
                .iter()
                .find(|(p, _)| *p == page)
                .map(|(_, rect)| rect)
                .expect("page visible")
        }

        fn scale(&self) -> f32 {
            self.reader.current_scale()
        }

        fn screen_point(&self, page: usize, x: f32, y: f32) -> Pos2 {
            let rect = self.page_rect(page);
            let scale = self.scale();
            Pos2::new(rect.min.x + x * scale, rect.min.y + y * scale)
        }

        fn clear_form_cache(&mut self) {
            self.reader.form_index.clear();
            self.reader.form_index_pending.clear();
            self.reader.loaded_form_pages.clear();
            self.reader.loaded_form_pages.insert(0);
        }

        fn settle_form_editor(&mut self) -> bool {
            for _ in 0..120 {
                if self.reader.objects.form_editor_open() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(5));
                self.frame(Vec::new());
            }
            self.reader.objects.form_editor_open()
        }
    }

    fn p1_press(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        }
    }

    fn p1_annotation(index: usize, rect: arc_pdf_model::Rect) -> AnnotationSnapshot {
        let mut annot = hover_test_annotation(AnnotationSubtype::Text, rect);
        annot.index = index;
        annot
    }

    #[test]
    fn frame_cursor_and_press_share_top_hit_across_layers() {
        let mut harness = P1Harness::new();
        let height = harness.reader.info.page_sizes[0].height;
        let link_rect = arc_pdf_model::Rect::new(10.0, height - 60.0, 40.0, 20.0);
        harness.reader.links = vec![LinkSnapshot {
            page: PageId(0),
            rect: link_rect,
            target: arc_pdfium::LinkTarget::Destination { page: 0, y: 600.0 },
        }];
        harness.reader.annotations = vec![p1_annotation(
            0,
            arc_pdf_model::Rect::new(15.0, 45.0, 30.0, 20.0),
        )];
        let point = harness.screen_point(0, 25.0, 55.0);
        let cursor = harness.frame(vec![egui::Event::PointerMoved(point)]);
        assert_eq!(cursor, CursorIcon::PointingHand);
        let (resolved, _) = harness.reader.frame_cursor.as_ref().expect("frame cursor");
        assert!(matches!(resolved.owner, Some(input::Owner::Link { .. })));

        let icon = harness.frame(vec![p1_press(point, true)]);
        assert_eq!(icon, CursorIcon::PointingHand);
        assert!(harness.reader.pending_link_click.is_some());
        assert!(harness.reader.selection.anchor.is_none());
        harness.frame(vec![p1_press(point, false)]);
        assert_eq!(
            harness.reader.pending_overlay_action,
            Some(crate::overlays::OverlayAction::GoToDestination { page: 0, y: 600.0 })
        );
        assert!(harness.reader.selection.selection.is_none());

        harness.reader.links.clear();
        let cursor = harness.frame(vec![egui::Event::PointerMoved(point)]);
        assert_eq!(cursor, CursorIcon::Grab);
        let (resolved, _) = harness.reader.frame_cursor.as_ref().expect("frame cursor");
        assert!(matches!(
            resolved.owner,
            Some(input::Owner::Annotation { .. })
        ));
    }

    #[test]
    fn frame_multiple_clicks_in_one_frame_are_processed_in_order() {
        let mut harness = P1Harness::new();
        let height = harness.reader.info.page_sizes[0].height;
        harness.reader.links = vec![LinkSnapshot {
            page: PageId(0),
            rect: arc_pdf_model::Rect::new(90.0, height - 60.0, 40.0, 20.0),
            target: arc_pdfium::LinkTarget::Uri("https://example.com".into()),
        }];
        harness.reader.annotations = vec![
            p1_annotation(0, arc_pdf_model::Rect::new(10.0, 10.0, 20.0, 20.0)),
            p1_annotation(2, arc_pdf_model::Rect::new(10.0, 10.0, 20.0, 20.0)),
            p1_annotation(1, arc_pdf_model::Rect::new(200.0, 200.0, 30.0, 20.0)),
        ];
        let link_point = harness.screen_point(0, 110.0, 50.0);
        let annot_point = harness.screen_point(0, 210.0, 210.0);
        harness.frame(vec![
            p1_press(link_point, true),
            p1_press(link_point, false),
            p1_press(annot_point, true),
            p1_press(annot_point, false),
        ]);
        assert_eq!(
            harness.reader.pending_overlay_action,
            Some(crate::overlays::OverlayAction::OpenUri(
                "https://example.com".into()
            ))
        );
        assert_eq!(harness.reader.overlays.selected_annotation(), Some((0, 1)));

        harness.reader.pending_overlay_action = None;
        harness.reader.overlays.dismiss_annotation();
        let overlap = harness.screen_point(0, 20.0, 20.0);
        harness.frame(vec![p1_press(overlap, true), p1_press(overlap, false)]);
        assert_eq!(
            harness.reader.overlays.selected_annotation(),
            Some((0, 2)),
            "later annotation in the same layer wins regardless of insertion order"
        );
    }

    #[test]
    fn frame_overlay_and_popup_hold_pointer_ownership() {
        let mut harness = P1Harness::new();
        harness.reader.annotations = vec![p1_annotation(
            0,
            arc_pdf_model::Rect::new(10.0, 10.0, 30.0, 30.0),
        )];
        let point = harness.screen_point(0, 20.0, 20.0);
        harness.reader.overlays.open_context(
            point,
            "text".into(),
            harness.path.clone(),
        );
        harness.frame(vec![egui::Event::PointerMoved(point + Vec2::new(8.0, 8.0))]);
        harness.frame(vec![
            p1_press(point + Vec2::new(8.0, 8.0), true),
            p1_press(point + Vec2::new(8.0, 8.0), false),
        ]);
        assert!(harness.reader.pending_hit.is_none());
        assert!(harness.reader.selection.anchor.is_none());
        assert!(harness.reader.selection.selection.is_none());

        let mut popup = P1Harness::new();
        popup.reader.annotations = vec![p1_annotation(
            0,
            arc_pdf_model::Rect::new(10.0, 10.0, 30.0, 30.0),
        )];
        popup.reader.fillsign_prompt = Some((
            0,
            arc_pdf_model::Vec2::new(10.0, 10.0),
            arc_pdf_model::FillSignTool::Text,
            String::new(),
        ));
        popup.frame(Vec::new());
        let point = popup.screen_point(0, 20.0, 20.0);
        popup.frame(vec![p1_press(point, true), p1_press(point, false)]);
        assert!(popup.reader.pending_hit.is_none());
        assert!(popup.reader.selection.anchor.is_none());
        assert_eq!(popup.reader.overlays.selected_annotation(), None);
    }

    #[test]
    fn frame_other_widget_drag_blocks_page_gesture() {
        let mut harness = P1Harness::new();
        harness.reader.annotations = vec![p1_annotation(
            0,
            arc_pdf_model::Rect::new(10.0, 10.0, 30.0, 30.0),
        )];
        let point = harness.screen_point(0, 20.0, 20.0);
        let mut input = egui::RawInput {
            screen_rect: Some(harness.screen),
            ..Default::default()
        };
        input.events = vec![p1_press(point, true), p1_press(point, false)];
        let actor = &harness.actor;
        let path = harness.path.as_path();
        let reader = &mut harness.reader;
        let mut output = harness.ctx.run_ui(input, |ui| {
            ui.ctx().set_dragged_id(Id::unique("p1-other-widget"));
            assert_eq!(
                ui.ctx().dragged_id(),
                Some(Id::unique("p1-other-widget"))
            );
            reader.draw(ui, actor, path);
        });
        output.textures_delta.clear();
        assert!(harness.reader.pending_hit.is_none());
        assert!(harness.reader.selection.anchor.is_none());
        assert_eq!(harness.reader.overlays.selected_annotation(), None);
    }

    #[test]
    fn frame_release_outside_page_finalizes_active_selection() {
        let mut harness = P1Harness::new();
        let selection = futures::executor::block_on(harness.actor.select_text(
            PageId(0),
            0,
            12,
            1,
            false,
        ))
        .expect("select_text")
        .expect("selection snapshot")
        .expect("non-empty selection");
        let first = *selection.rects.first().expect("first rect");
        let last = *selection.rects.last().expect("last rect");
        let press = harness.screen_point(
            0,
            first.origin.x + 2.0,
            first.origin.y + first.size.height * 0.5,
        );
        let drag = harness.screen_point(
            0,
            last.origin.x + last.size.width - 2.0,
            last.origin.y + last.size.height * 0.5,
        );
        harness.frame(vec![
            egui::Event::PointerMoved(press),
            p1_press(press, true),
        ]);
        assert!(harness.reader.selection.anchor.is_some());
        harness.frame(vec![egui::Event::PointerMoved(drag)]);
        let outside = Pos2::new(950.0, 450.0);
        harness.frame(vec![
            egui::Event::PointerMoved(outside),
            p1_press(outside, false),
        ]);
        for _ in 0..80 {
            if !harness.reader.selection.releasing && harness.reader.selection.committed {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            harness.frame(Vec::new());
        }
        assert!(harness.reader.selection.anchor.is_none());
        assert!(harness.reader.pending_hit.is_none());
        assert!(harness.reader.selection.committed);
        assert!(
            harness
                .reader
                .selected_text()
                .is_some_and(|text| !text.is_empty()),
            "drag released outside the page must still produce a selection"
        );
    }

    #[test]
    fn frame_late_hit_replays_once_after_release() {
        let mut harness = P1Harness::new();
        let selection = futures::executor::block_on(harness.actor.select_text(
            PageId(0),
            0,
            12,
            1,
            false,
        ))
        .expect("select_text")
        .expect("selection snapshot")
        .expect("non-empty selection");
        let first = *selection.rects.first().expect("first rect");
        let last = *selection.rects.last().expect("last rect");
        let press = harness.screen_point(
            0,
            first.origin.x + 2.0,
            first.origin.y + first.size.height * 0.5,
        );
        let drag = harness.screen_point(
            0,
            last.origin.x + last.size.width - 2.0,
            last.origin.y + last.size.height * 0.5,
        );
        harness.frame(vec![
            egui::Event::PointerMoved(press),
            p1_press(press, true),
        ]);
        assert!(
            harness.reader.pending_hit.is_some(),
            "press must leave the hit pending for the actor"
        );
        harness.frame(vec![egui::Event::PointerMoved(drag)]);
        harness.frame(vec![p1_press(drag, false)]);
        for _ in 0..80 {
            if harness.reader.selection.committed && harness.reader.pending_hit.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            harness.frame(Vec::new());
        }
        assert!(harness.reader.pending_hit.is_none());
        assert!(harness.reader.selection.committed);
        assert!(harness
            .reader
            .selected_text()
            .is_some_and(|text| !text.is_empty()));
    }

    #[test]
    fn frame_double_click_rejects_stale_gesture() {
        let mut harness = P1Harness::new();
        let selection = futures::executor::block_on(harness.actor.select_text(
            PageId(0),
            0,
            8,
            1,
            false,
        ))
        .expect("select_text")
        .expect("selection snapshot")
        .expect("non-empty selection");
        let rect = *selection.rects.first().expect("first rect");
        let point = harness.screen_point(
            0,
            rect.origin.x + 2.0,
            rect.origin.y + rect.size.height * 0.5,
        );
        harness.frame_with_time(
            vec![egui::Event::PointerMoved(point), p1_press(point, true)],
            Some(1.0),
        );
        let first_gesture = harness.reader.selection.gesture_id;
        harness.frame_with_time(vec![p1_press(point, false)], Some(1.05));
        harness.frame_with_time(vec![p1_press(point, true)], Some(1.10));
        harness.frame_with_time(vec![p1_press(point, false)], Some(1.15));
        for _ in 0..80 {
            if harness.reader.selection.committed && harness.reader.pending_hit.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            harness.frame(Vec::new());
        }
        assert!(harness.reader.selection.committed);
        assert!(harness.reader.selection.gesture_id > first_gesture);
        if let Some(pending) = harness.reader.pending_hit.as_ref() {
            assert_eq!(
                pending.pending.token.gesture_id,
                harness.reader.selection.gesture_id
            );
        }
        assert!(harness
            .reader
            .selected_text()
            .is_some_and(|text| !text.is_empty()));
    }

    #[test]
    fn stale_hits_discarded_after_document_switch_and_content_change() {
        let mut harness = P1Harness::new();
        let point = harness.screen_point(0, 40.0, 40.0);
        harness.frame(vec![
            egui::Event::PointerMoved(point),
            p1_press(point, true),
        ]);
        assert!(harness.reader.pending_hit.is_some());
        harness.reader.on_document_switched();
        assert!(harness.reader.pending_hit.is_none());
        assert!(harness.reader.selection.anchor.is_none());
        assert!(harness.reader.hit_index.page(0).is_none());
        harness.frame(vec![p1_press(point, false)]);
        assert!(harness.reader.selection.selection.is_none());
        assert!(!harness.reader.selection.committed);

        harness.reader.on_tool_switch();
        harness.reader.form_index.set_page(0, Vec::new());
        harness.frame(vec![
            egui::Event::PointerMoved(point),
            p1_press(point, true),
        ]);
        assert!(harness.reader.pending_hit.is_some());
        let next_generation = harness.reader.content_generation + 1;
        harness.reader.apply_edit_generation(next_generation);
        assert!(harness.reader.pending_hit.is_none());
        assert!(harness.reader.selection.anchor.is_none());
        assert!(harness.reader.hit_index.page(0).is_none());
        assert!(harness.reader.form_index.candidates(0).is_empty());
        harness.frame(vec![p1_press(point, false)]);
        assert!(harness.reader.selection.selection.is_none());
    }

    #[test]
    fn hit_index_parity_with_actor_and_zoom_round_trip() {
        let mut harness = P1Harness::new();
        let model = futures::executor::block_on(
            harness.actor.extract_text(PageId(0)),
        )
        .expect("extract_text")
        .expect("text model");
        let height = harness.reader.info.page_sizes[0].height;
        let usable = harness.reader.hit_index.set_page(0, &model, height, 0);
        let reason = harness
            .reader
            .hit_index
            .page(0)
            .and_then(|page| page.fallback_reason);
        assert!(
            !usable,
            "smoke.pdf text model is expected to be cache-ineligible"
        );
        assert!(
            matches!(
                reason,
                Some(input::TextIndexFallbackReason::Ligature)
                    | Some(input::TextIndexFallbackReason::Overlap)
                    | Some(input::TextIndexFallbackReason::NonIsomorphic)
            ),
            "unexpected fallback reason: {reason:?}"
        );
        let character = model
            .characters
            .iter()
            .find(|character| {
                !character.is_hard_line_break
                    && !character.is_soft_line_break
                    && character.rect.size.width > 0.0
                    && character.rect.size.height > 0.0
            })
            .expect("character");
        let center = arc_pdf_model::Vec2::new(
            character.rect.origin.x + character.rect.size.width * 0.5,
            height - character.rect.origin.y - character.rect.size.height * 0.5,
        );
        let actor_hit = futures::executor::block_on(
            harness.actor.hit_test_text(PageId(0), center),
        )
        .expect("hit_test_text")
        .expect("hit result");
        assert_eq!(
            harness
                .reader
                .hit_index
                .compare_with_actor(0, center, input::TEXT_HIT_TOLERANCE, actor_hit),
            input::ParityResult::Unavailable
        );
        let mut checked = 0usize;
        for character in &model.characters {
            if character.is_hard_line_break || character.is_soft_line_break {
                continue;
            }
            if character.rect.size.width <= 0.0 || character.rect.size.height <= 0.0 {
                continue;
            }
            let center = arc_pdf_model::Vec2::new(
                character.rect.origin.x + character.rect.size.width * 0.5,
                height - character.rect.origin.y - character.rect.size.height * 0.5,
            );
            let actor_hit = futures::executor::block_on(
                harness.actor.hit_test_text(PageId(0), center),
            )
            .expect("hit_test_text")
            .expect("hit result")
            .expect("actor hit at character center");
            assert!(actor_hit < model.characters.len());
            let selection = futures::executor::block_on(
                harness
                    .actor
                    .select_text(PageId(0), actor_hit, actor_hit + 1, 0, false),
            )
            .expect("select_text")
            .expect("selection snapshot")
            .expect("selection");
            assert_eq!(selection.start, actor_hit);
            assert_eq!(selection.count, 1);
            let bounds = selection.bounds().expect("selection bounds");
            assert!(
                center.x >= bounds.origin.x - input::TEXT_HIT_TOLERANCE
                    && center.x
                        <= bounds.origin.x + bounds.size.width + input::TEXT_HIT_TOLERANCE
                    && center.y >= bounds.origin.y - input::TEXT_HIT_TOLERANCE
                    && center.y
                        <= bounds.origin.y + bounds.size.height + input::TEXT_HIT_TOLERANCE,
                "actor hit {actor_hit} selection {bounds:?} must cover {center:?}"
            );
            checked += 1;
            if checked >= 8 {
                break;
            }
        }
        assert!(checked > 0, "smoke.pdf must expose text characters");
        let far = arc_pdf_model::Vec2::new(
            harness.reader.info.page_sizes[0].width - 4.0,
            height - 4.0,
        );
        let actor_miss = futures::executor::block_on(
            harness.actor.hit_test_text(PageId(0), far),
        )
        .expect("hit_test_text")
        .expect("hit result");
        assert_eq!(actor_miss, None);
        for scale in [0.5, 1.0, 2.0] {
            let size = harness.reader.info.page_sizes[0];
            let page_rect = Rect::from_min_size(
                Pos2::new(12.0, 34.0),
                Vec2::new(size.width * scale, size.height * scale),
            );
            let transform = input::PageTransform::new(
                page_rect,
                Vec2::new(size.width, size.height),
                scale,
                (0.0, 0.0),
                input::PageRotation::None,
            );
            let char_rect = arc_pdf_model::Rect::new(40.0, 60.0, 6.0, 12.0);
            let screen = transform.unrotated_rect_to_screen(model_rect_to_egui(char_rect));
            let back = transform.screen_to_unrotated(screen.center());
            assert!((back.x - 43.0).abs() < 1e-3);
            assert!((back.y - 66.0).abs() < 1e-3);
        }
    }

    #[test]
    fn form_candidate_wins_router_and_falls_back_to_text_and_actor() {
        let mut harness = P1Harness::new();
        let model = futures::executor::block_on(
            harness.actor.extract_text(PageId(0)),
        )
        .expect("extract_text")
        .expect("text model");
        let height = harness.reader.info.page_sizes[0].height;
        harness.reader.hit_index.set_page(0, &model, height, 0);
        let character = model
            .characters
            .iter()
            .find(|character| {
                !character.is_hard_line_break
                    && !character.is_soft_line_break
                    && character.rect.size.width > 0.0
            })
            .expect("character");
        let char_center = arc_pdf_model::Vec2::new(
            character.rect.origin.x + character.rect.size.width * 0.5,
            height - character.rect.origin.y - character.rect.size.height * 0.5,
        );
        let candidate = input::FormWidgetCandidate {
            page: 0,
            rect: arc_pdf_model::Rect::new(
                character.rect.origin.x - 2.0,
                height - character.rect.origin.y - character.rect.size.height - 2.0,
                40.0,
                16.0,
            ),
            name: "customer".into(),
            field_type: 1,
            flags: 1,
            value: "Alice".into(),
        };
        assert!(candidate.requires_actor_confirmation());
        harness.reader.form_index.set_page(0, vec![candidate]);
        let page_rect = harness.page_rect(0);
        let scale = harness.scale();
        let router = harness.reader.page_router(0, page_rect, scale);
        let transform = harness.reader.page_transform(0, page_rect, scale);
        let screen_center = transform.unrotated_to_screen(char_center);
        let top = router
            .top(screen_center, input::PageTool::Read)
            .expect("form top hit");
        match &top.owner {
            input::Owner::Form {
                field_name,
                read_only,
                ..
            } => {
                assert_eq!(field_name, "customer");
                assert!(*read_only);
            }
            other => panic!("expected form owner, got {other:?}"),
        }
        let cursor = harness.frame(vec![egui::Event::PointerMoved(screen_center)]);
        assert_eq!(cursor, CursorIcon::Default);
        harness.reader.form_index.clear();
        let mut cursor = harness.frame(vec![egui::Event::PointerMoved(screen_center)]);
        for _ in 0..120 {
            if cursor == CursorIcon::Text {
                break;
            }
            cursor = harness.frame(Vec::new());
        }
        assert_eq!(cursor, CursorIcon::Text);
    }

    #[test]
    fn rotated_and_cropped_page_router_maps_coordinates_consistently() {
        let mut harness = P1Harness::new();
        harness.reader.info.page_rotations[0] = 1;
        let annot_rect = arc_pdf_model::Rect::new(100.0, 100.0, 10.0, 10.0);
        harness.reader.annotations = vec![p1_annotation(0, annot_rect)];
        let page_rect = harness.page_rect(0);
        let scale = harness.scale();
        let transform = harness.reader.page_transform(0, page_rect, scale);
        let expected = transform.unrotated_rect_to_screen(model_rect_to_egui(annot_rect));
        let router = harness.reader.page_router(0, page_rect, scale);
        assert!(matches!(
            router
                .top(expected.center(), input::PageTool::Read)
                .map(|hit| &hit.owner),
            Some(input::Owner::Annotation { .. })
        ));
        let unrotated_center = Pos2::new(
            page_rect.min.x + (annot_rect.origin.x + 5.0) * scale,
            page_rect.min.y + (annot_rect.origin.y + 5.0) * scale,
        );
        assert!(router
            .top(unrotated_center, input::PageTool::Read)
            .is_none());

        harness.reader.info.page_rotations[0] = 0;
        harness.reader.crop_offsets.insert(0, (15.0, 25.0));
        let transform = harness.reader.page_transform(0, page_rect, scale);
        let expected = transform.unrotated_rect_to_screen(model_rect_to_egui(annot_rect));
        let router = harness.reader.page_router(0, page_rect, scale);
        assert!(matches!(
            router
                .top(expected.center(), input::PageTool::Read)
                .map(|hit| &hit.owner),
            Some(input::Owner::Annotation { .. })
        ));
        let uncropped = Pos2::new(
            page_rect.min.x + (annot_rect.origin.x + 5.0) * scale,
            page_rect.min.y + (annot_rect.origin.y + 5.0) * scale,
        );
        assert!(router
            .top(uncropped, input::PageTool::Read)
            .is_none());
    }

    fn p1_text_model(
        height: f32,
        x: f32,
        top_y: f32,
        width: f32,
        glyph_height: f32,
    ) -> arc_pdf_model::TextModel {
        let pdf_y = height - top_y - glyph_height;
        let glyph = arc_pdf_model::GlyphInfo::simple(
            'A' as u32,
            'A',
            arc_pdf_model::Vec2::new(x, pdf_y),
            arc_pdf_model::Rect::new(x, pdf_y, width, glyph_height),
        );
        arc_pdf_model::TextModel::from_runs(
            PageId(0),
            vec![arc_pdf_model::TextRun {
                font_name: "Helvetica".into(),
                font_size: 12.0,
                matrix_e: 0.0,
                matrix_f: 0.0,
                char_spacing: 0.0,
                word_spacing: 0.0,
                glyphs: vec![glyph],
            }],
        )
    }

    fn p1_form_candidate(rect: arc_pdf_model::Rect, name: &str) -> input::FormWidgetCandidate {
        input::FormWidgetCandidate {
            page: 0,
            rect,
            name: name.into(),
            field_type: 1,
            flags: 1,
            value: "Alice".into(),
        }
    }

    #[test]
    fn frame_form_over_text_wins_without_text_selection_and_falls_back() {
        let mut harness = P1Harness::new();
        harness.reader.annotations.clear();
        harness.reader.links.clear();
        let height = harness.reader.info.page_sizes[0].height;
        let model = p1_text_model(height, 100.0, 94.0, 20.0, 12.0);
        assert!(harness.reader.hit_index.set_page(0, &model, height, 0));
        harness.reader.form_index.set_page(
            0,
            vec![p1_form_candidate(
                arc_pdf_model::Rect::new(95.0, 90.0, 30.0, 20.0),
                "customer",
            )],
        );
        let point = harness.screen_point(0, 110.0, 100.0);
        let router = harness
            .reader
            .page_router(0, harness.page_rect(0), harness.scale());
        let top = router
            .top(point, input::PageTool::Read)
            .expect("top hit");
        assert!(matches!(top.owner, input::Owner::Form { .. }));

        harness.frame(vec![p1_press(point, true)]);
        assert!(harness.reader.selection.anchor.is_none());
        assert!(harness.reader.pending_hit.is_none());
        assert!(harness.reader.selection_pending.is_none());
        harness.frame(vec![p1_press(point, false)]);
        assert_eq!(harness.reader.objects.form_query_count(), 1);
        assert!(harness.reader.selection.selection.is_none());
        assert!(harness.reader.pending_hit.is_none());

        harness.reader.form_index.set_page(0, Vec::new());
        assert_eq!(
            harness.reader.form_index.state(0),
            input::FormPageState::Loaded
        );
        harness.frame(vec![p1_press(point, true)]);
        assert!(harness.reader.selection.anchor.is_some());
        assert!(harness.reader.pending_hit.is_some());
        assert_eq!(harness.reader.objects.form_query_count(), 1);
        harness.frame(vec![p1_press(point, false)]);
        assert_eq!(harness.reader.objects.form_query_count(), 1);
    }

    #[test]
    fn frame_link_and_annotation_over_form_do_not_query_form() {
        let mut harness = P1Harness::new();
        let height = harness.reader.info.page_sizes[0].height;
        let model = p1_text_model(height, 100.0, 94.0, 20.0, 12.0);
        assert!(harness.reader.hit_index.set_page(0, &model, height, 0));
        harness.reader.links = vec![LinkSnapshot {
            page: PageId(0),
            rect: arc_pdf_model::Rect::new(95.0, height - 110.0, 30.0, 20.0),
            target: arc_pdfium::LinkTarget::Uri("https://example.com".into()),
        }];
        harness.reader.form_index.set_page(
            0,
            vec![p1_form_candidate(
                arc_pdf_model::Rect::new(95.0, 90.0, 30.0, 20.0),
                "customer",
            )],
        );
        let link_point = harness.screen_point(0, 110.0, 100.0);
        harness.frame(vec![
            p1_press(link_point, true),
            p1_press(link_point, false),
        ]);
        assert_eq!(
            harness.reader.pending_overlay_action,
            Some(crate::overlays::OverlayAction::OpenUri(
                "https://example.com".into()
            ))
        );
        assert_eq!(harness.reader.objects.form_query_count(), 0);
        assert!(harness.reader.selection.selection.is_none());
        assert!(harness.reader.pending_hit.is_none());

        harness.reader.pending_overlay_action = None;
        harness.reader.links.clear();
        harness.reader.annotations = vec![p1_annotation(
            0,
            arc_pdf_model::Rect::new(100.0, 94.0, 20.0, 12.0),
        )];
        harness.reader.overlays.dismiss_annotation();
        let annot_point = harness.screen_point(0, 110.0, 100.0);
        harness.frame(vec![
            p1_press(annot_point, true),
            p1_press(annot_point, false),
        ]);
        assert_eq!(harness.reader.overlays.selected_annotation(), Some((0, 0)));
        assert_eq!(harness.reader.objects.form_query_count(), 0);
        assert!(harness.reader.selection.selection.is_none());
        assert!(harness.reader.pending_hit.is_none());
    }

    #[test]
    fn frame_cold_form_cache_confirms_form_and_respects_priority() {
        let mut harness = P1Harness::open("form.pdf");
        let widgets = futures::executor::block_on(
            harness.actor.form_widgets(PageId(0)),
        )
        .expect("form_widgets")
        .expect("widgets");
        let field = widgets
            .iter()
            .find(|widget| widget.name == "Text Box")
            .expect("Text Box widget");
        let cx = field.rect.origin.x + field.rect.size.width * 0.5;
        let cy = field.rect.origin.y + field.rect.size.height * 0.5;
        let point = harness.screen_point(0, cx, cy);
        let height = harness.reader.info.page_sizes[0].height;
        let model = p1_text_model(height, cx - 10.0, cy - 6.0, 20.0, 12.0);
        assert!(harness.reader.hit_index.set_page(0, &model, height, 0));

        harness.clear_form_cache();
        assert_eq!(
            harness.reader.form_index.state(0),
            input::FormPageState::NotLoaded
        );
        harness.frame(vec![p1_press(point, true)]);
        assert!(harness.reader.selection.anchor.is_none());
        assert!(harness.reader.pending_hit.is_none());
        harness.frame(vec![p1_press(point, false)]);
        assert_eq!(harness.reader.objects.form_query_count(), 1);
        assert!(harness.reader.selection.selection.is_none());
        assert!(harness.reader.pending_hit.is_none());
        assert!(harness.settle_form_editor(), "cold form field must open editor");
        let (page, _, value) = harness.reader.objects.form_field().expect("form editor");
        assert_eq!(*page, PageId(0));
        assert_eq!(value, "");
        harness.reader.objects.cancel_form_editor();
        harness.reader.objects.cancel_interaction();
        harness.frame(Vec::new());

        harness.clear_form_cache();
        harness.reader.form_index.mark_unavailable(0);
        assert_eq!(
            harness.reader.form_index.state(0),
            input::FormPageState::Unavailable
        );
        let queries = harness.reader.objects.form_query_count();
        harness.reader.links = vec![LinkSnapshot {
            page: PageId(0),
            rect: arc_pdf_model::Rect::new(
                field.rect.origin.x,
                height - field.rect.origin.y - field.rect.size.height,
                field.rect.size.width,
                field.rect.size.height,
            ),
            target: arc_pdfium::LinkTarget::Uri("https://example.com".into()),
        }];
        harness.frame(vec![p1_press(point, true), p1_press(point, false)]);
        assert_eq!(
            harness.reader.pending_overlay_action,
            Some(crate::overlays::OverlayAction::OpenUri(
                "https://example.com".into()
            ))
        );
        assert_eq!(harness.reader.objects.form_query_count(), queries);
        assert!(!harness.reader.objects.form_editor_open());
        assert!(harness.reader.selection.selection.is_none());

        harness.reader.pending_overlay_action = None;
        harness.reader.links.clear();
        harness.reader.annotations = vec![p1_annotation(0, field.rect)];
        harness.reader.overlays.dismiss_annotation();
        harness.frame(vec![p1_press(point, true), p1_press(point, false)]);
        assert_eq!(harness.reader.overlays.selected_annotation(), Some((0, 0)));
        assert_eq!(harness.reader.objects.form_query_count(), queries);
        assert!(!harness.reader.objects.form_editor_open());
        assert!(harness.reader.selection.selection.is_none());

        harness.reader.annotations.clear();
        harness.reader.overlays.dismiss_annotation();
        harness.frame(vec![p1_press(point, true)]);
        assert!(harness.reader.selection.anchor.is_none());
        assert!(harness.reader.pending_hit.is_none());
        harness.frame(vec![p1_press(point, false)]);
        assert_eq!(harness.reader.objects.form_query_count(), queries + 1);
        assert!(harness.settle_form_editor(), "unavailable index must confirm via actor");
        harness.reader.objects.cancel_form_editor();
        harness.reader.objects.cancel_interaction();
        harness.frame(Vec::new());

        harness.reader.form_index.set_page(0, Vec::new());
        assert_eq!(
            harness.reader.form_index.state(0),
            input::FormPageState::Loaded
        );
        let queries = harness.reader.objects.form_query_count();
        harness.frame(vec![p1_press(point, true)]);
        assert!(harness.reader.selection.anchor.is_some());
        assert!(harness.reader.pending_hit.is_some());
        harness.frame(vec![p1_press(point, false)]);
        assert_eq!(harness.reader.objects.form_query_count(), queries);
        assert!(!harness.reader.objects.form_editor_open());

        harness.reader.form_index.mark_unavailable(0);
        let text_model = futures::executor::block_on(
            harness.actor.extract_text(PageId(0)),
        )
        .expect("extract_text")
        .expect("text model");
        let character = text_model
            .characters
            .iter()
            .find(|character| {
                !character.is_hard_line_break
                    && !character.is_soft_line_break
                    && character.rect.size.width > 0.0
                    && character.rect.size.height > 0.0
            })
            .expect("form.pdf text character");
        let text_center = arc_pdf_model::Vec2::new(
            character.rect.origin.x + character.rect.size.width * 0.5,
            height - character.rect.origin.y - character.rect.size.height * 0.5,
        );
        assert!(
            text_center.x < field.rect.origin.x
                || text_center.x > field.rect.origin.x + field.rect.size.width
                || text_center.y < field.rect.origin.y
                || text_center.y > field.rect.origin.y + field.rect.size.height
        );
        let text_point = harness.screen_point(0, text_center.x, text_center.y);
        let queries = harness.reader.objects.form_query_count();
        harness.frame(vec![p1_press(text_point, true)]);
        assert!(harness.reader.selection.anchor.is_none());
        harness.frame(vec![p1_press(text_point, false)]);
        assert_eq!(harness.reader.objects.form_query_count(), queries + 1);
        assert!(!harness.reader.objects.form_editor_open());
        for _ in 0..120 {
            if harness.reader.selection.committed {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            harness.frame(Vec::new());
        }
        assert!(harness.reader.selection.committed);
        assert!(harness.reader.pending_hit.is_none());
    }

    #[test]
    fn frame_cold_form_cache_drag_and_point_tools_recover_on_miss() {
        let mut harness = P1Harness::open("form.pdf");
        harness.clear_form_cache();
        assert_eq!(
            harness.reader.form_index.state(0),
            input::FormPageState::NotLoaded
        );
        let initial = futures::executor::block_on(
            harness.actor.select_text(PageId(0), 0, 5, 1, false),
        )
        .expect("select_text")
        .expect("selection snapshot")
        .expect("non-empty selection");
        let quad = *initial.rects.first().expect("first line box");
        let press = harness.screen_point(
            0,
            quad.origin.x + 2.0,
            quad.origin.y + quad.size.height * 0.5,
        );
        let release = harness.screen_point(
            0,
            quad.origin.x + quad.size.width - 2.0,
            quad.origin.y + quad.size.height * 0.5,
        );
        harness.frame(vec![
            egui::Event::PointerMoved(press),
            p1_press(press, true),
        ]);
        assert!(harness.reader.selection.anchor.is_none());
        assert!(harness.reader.pending_hit.is_none());
        harness.frame(vec![egui::Event::PointerMoved(release)]);
        harness.frame(vec![p1_press(release, false)]);
        assert_eq!(harness.reader.objects.form_query_count(), 1);
        assert!(harness.reader.pending_form_probe.is_some());
        assert!(!harness.reader.objects.form_editor_open());
        for _ in 0..120 {
            if harness
                .reader
                .selected_text()
                .is_some_and(|text| !text.is_empty())
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            harness.frame(Vec::new());
        }
        assert!(
            harness
                .reader
                .selected_text()
                .is_some_and(|text| !text.is_empty()),
            "cold drag must replay text selection after form miss"
        );
        assert!(harness.reader.selection.committed);
        assert_eq!(harness.reader.objects.form_query_count(), 1);
        assert!(!harness.reader.objects.form_editor_open());
        assert_eq!(
            harness.reader.form_index.state(0),
            input::FormPageState::NotLoaded
        );

        harness.reader.clear_selection();
        harness.reader.set_markup_style(
            crate::workmode_toolbar::MarkupTool::Note,
            (1.0, 0.84, 0.0),
            2.0,
        );
        harness.clear_form_cache();
        let note_point = harness.screen_point(0, 60.0, 60.0);
        let queries = harness.reader.objects.form_query_count();
        harness.frame(vec![p1_press(note_point, true)]);
        assert!(harness.reader.selection.anchor.is_none());
        harness.frame(vec![p1_press(note_point, false)]);
        assert_eq!(harness.reader.objects.form_query_count(), queries + 1);
        assert!(!harness.reader.objects.form_editor_open());
        assert!(harness.reader.selection.selection.is_none());
        for _ in 0..120 {
            if harness
                .reader
                .annotations
                .iter()
                .any(|annotation| annotation.contents == "Note")
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            harness.frame(Vec::new());
        }
        assert!(
            harness
                .reader
                .annotations
                .iter()
                .any(|annotation| annotation.contents == "Note"),
            "Note tool must place annotation after form miss"
        );

        harness.reader.clear_selection();
        harness.reader.set_markup_style(
            crate::workmode_toolbar::MarkupTool::Emoji,
            (1.0, 0.84, 0.0),
            2.0,
        );
        harness.clear_form_cache();
        let emoji_point = harness.screen_point(0, 60.0, 100.0);
        let queries = harness.reader.objects.form_query_count();
        harness.frame(vec![p1_press(emoji_point, true)]);
        assert!(harness.reader.selection.anchor.is_none());
        harness.frame(vec![p1_press(emoji_point, false)]);
        assert_eq!(harness.reader.objects.form_query_count(), queries + 1);
        assert!(!harness.reader.objects.form_editor_open());
        assert!(harness.reader.selection.selection.is_none());
        for _ in 0..120 {
            if harness
                .reader
                .annotations
                .iter()
                .any(|annotation| annotation.contents == "⭐")
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            harness.frame(Vec::new());
        }
        assert!(
            harness
                .reader
                .annotations
                .iter()
                .any(|annotation| annotation.contents == "⭐"),
            "Emoji tool must place annotation after form miss"
        );
    }

    #[test]
    fn page_pointer_bypass_reads_are_absent_from_canvas() {
        let source = include_str!("canvas.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .unwrap_or(source);
        for needle in [
            "input.pointer.",
            "interact_pointer_pos",
            "press_origin",
            "response.interact",
        ] {
            assert!(
                !production.contains(needle),
                "canvas must read page pointers through PagePointer: found {needle}"
            );
        }
    }

    #[test]
    fn edit_reply_only_rolls_back_preview_when_token_matches() {
        use crate::pending_edit::EditRequest;
        use arc_pdf_model::{FillSignEdit, FillSignTool, PageId};
        use futures::executor::block_on;

        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/smoke.pdf");
        let actor = PdfiumActor::spawn_thread();
        let info = block_on(actor.open(&fixture))
            .expect("open reply")
            .expect("document info");
        let mut reader = ReaderState::new(info, &actor, TextureFormat::Rgba8Unorm);
        let fill_sign = |page: u32| {
            EditRequest::FillSign(FillSignEdit {
                page: PageId(page),
                tool: FillSignTool::Text,
                rect: arc_pdf_model::Rect::new(10.0, 10.0, 40.0, 20.0),
                text: "x".to_owned(),
                points: Vec::new(),
                color: (0.0, 0.0, 0.0),
                font_size: 14.0,
                image_bytes: None,
            })
        };
        let settle = |reader: &mut ReaderState, actor: &PdfiumActor| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                reader.poll_pending_edits(actor);
                if reader.pending_edits.is_idle() {
                    break;
                }
                assert!(Instant::now() < deadline, "pending edits did not settle");
                std::thread::sleep(Duration::from_millis(1));
            }
        };

        let first_preview = reader.begin_edit_preview();
        reader.fillsign_prompt = Some((
            0,
            arc_pdf_model::Vec2::new(10.0, 10.0),
            FillSignTool::Text,
            "x".to_owned(),
        ));
        let first_id = reader.enqueue_edit(fill_sign(999));
        reader.pending_edits.flush(&actor);
        let newer_preview = reader.begin_edit_preview();
        assert_ne!(first_preview, newer_preview);
        settle(&mut reader, &actor);
        assert_eq!(
            reader.pending_edits.current_preview(),
            Some(newer_preview),
            "late reply must not clear a newer preview"
        );
        assert!(
            reader.fillsign_prompt.is_some(),
            "late failure must not roll back a newer preview"
        );
        assert!(reader.pending_edits.has_failures());
        assert!(reader
            .pending_edit_messages
            .iter()
            .any(|message| message.contains("Fill & Sign")
                && message.contains(&format!("#{first_id}"))));

        reader.pending_edit_messages.clear();
        let _token = reader.begin_edit_preview();
        reader.fillsign_prompt = Some((
            0,
            arc_pdf_model::Vec2::new(10.0, 10.0),
            FillSignTool::Text,
            "y".to_owned(),
        ));
        let second_id = reader.enqueue_edit(fill_sign(999));
        assert!(second_id > first_id);
        reader.pending_edits.flush(&actor);
        settle(&mut reader, &actor);
        assert_eq!(reader.pending_edits.current_preview(), None);
        assert!(
            reader.fillsign_prompt.is_none(),
            "matching failure must roll back the preview"
        );
    }

    #[test]
    fn annotation_impact_invalidates_only_affected_page_indexes() {
        use crate::pending_edit::{CompletedEdit, EditKind, EditValue};
        use arc_pdf_model::{PageId, Rect};
        use arc_pdf_worker::{EditImpact, PendingEditOutcome, Scope};
        use arc_pdfium::{LinkSnapshot, LinkTarget};
        use futures::executor::block_on;

        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/smoke.pdf");
        let actor = PdfiumActor::spawn_thread();
        block_on(actor.open(&fixture))
            .expect("open reply")
            .expect("document info");
        block_on(actor.insert_blank_page(1, 612.0, 792.0))
            .expect("insert reply")
            .expect("insert blank page");
        let info = block_on(actor.metadata())
            .expect("metadata reply")
            .expect("metadata");
        assert_eq!(info.page_sizes.len(), 2);
        let mut reader = ReaderState::new(info, &actor, TextureFormat::Rgba8Unorm);

        let populate = |reader: &mut ReaderState| {
            reader.form_index.clear();
            reader.form_index_pending.clear();
            reader.loaded_form_pages.clear();
            reader.links.clear();
            reader.links_pending.clear();
            reader.linked_pages.clear();
            for page in [0usize, 1] {
                reader.form_index.set_page(
                    page,
                    vec![input::FormWidgetCandidate {
                        page,
                        rect: Rect::new(10.0, 10.0, 20.0, 10.0),
                        name: format!("field-{page}"),
                        field_type: 0,
                        flags: 0,
                        value: String::new(),
                    }],
                );
                reader.loaded_form_pages.insert(page);
                reader.links.push(LinkSnapshot {
                    page: PageId(page as u32),
                    rect: Rect::new(10.0, 10.0, 20.0, 10.0),
                    target: LinkTarget::Uri(format!("https://example.com/{page}")),
                });
                reader.linked_pages.insert(page);
            }
        };
        let complete = |reader: &mut ReaderState, impact: EditImpact| {
            let completion = CompletedEdit {
                edit_id: 1,
                kind: EditKind::Markup,
                preview_matched: false,
                outcome: PendingEditOutcome::Changed {
                    impact,
                    generation: reader.content_generation,
                },
                value: EditValue::None,
            };
            reader.apply_completed_edits(&actor, vec![completion]);
        };

        populate(&mut reader);
        let revision = reader.annotations_revision;
        complete(
            &mut reader,
            EditImpact::page(Scope::Comments, PageId(0)),
        );
        assert_eq!(reader.annotations_revision, revision + 1);
        assert!(reader.annotations_pending.is_some());
        assert_eq!(reader.form_index.state(0), input::FormPageState::Loaded);
        assert_eq!(reader.form_index.state(1), input::FormPageState::Loaded);
        assert!(reader.loaded_form_pages.contains(&0));
        assert!(reader.loaded_form_pages.contains(&1));
        assert_eq!(reader.links.len(), 2);
        assert!(reader.linked_pages.contains(&0));
        assert!(reader.linked_pages.contains(&1));

        populate(&mut reader);
        complete(&mut reader, EditImpact::page(Scope::Form, PageId(0)));
        assert_eq!(reader.form_index.state(0), input::FormPageState::NotLoaded);
        assert_eq!(reader.form_index.state(1), input::FormPageState::Loaded);
        assert!(!reader.loaded_form_pages.contains(&0));
        assert!(reader.loaded_form_pages.contains(&1));
        assert_eq!(reader.links.len(), 2);
        assert!(reader.linked_pages.contains(&0));
        assert!(reader.linked_pages.contains(&1));

        populate(&mut reader);
        complete(&mut reader, EditImpact::page(Scope::Links, PageId(0)));
        assert_eq!(reader.links.len(), 1);
        assert_eq!(reader.links[0].page, PageId(1));
        assert!(!reader.linked_pages.contains(&0));
        assert!(reader.linked_pages.contains(&1));
        assert_eq!(reader.form_index.state(0), input::FormPageState::Loaded);
        assert_eq!(reader.form_index.state(1), input::FormPageState::Loaded);

        populate(&mut reader);
        reader.apply_impact_refresh(&actor, &EditImpact::all(Scope::Comments));
        assert_eq!(reader.form_index.state(0), input::FormPageState::NotLoaded);
        assert_eq!(reader.form_index.state(1), input::FormPageState::NotLoaded);
        assert!(reader.linked_pages.is_empty());
        assert!(reader.links.is_empty());

        populate(&mut reader);
        reader.apply_impact_refresh(
            &actor,
            &EditImpact::page(Scope::Comments, PageId(99)),
        );
        assert_eq!(reader.form_index.state(0), input::FormPageState::NotLoaded);
        assert_eq!(reader.form_index.state(1), input::FormPageState::NotLoaded);
        assert!(reader.linked_pages.is_empty());
    }

}
