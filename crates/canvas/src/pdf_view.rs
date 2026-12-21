//! `PdfView`: page geometry, scroll viewport, visible-page lifecycle and paint.
//!
//! Mirrors Swift `PDFView + DocumentView` responsibilities. Each page in the
//! prefetch band owns a `PageView` entity; the entity (and its tiles) dies
//! after 150ms outside the band.

mod drawing;
mod edit;
mod read_hover;
mod selection;

/// Memory diagnostic sink (works in release, where `log` is capped at Error).
/// Records whole-page raster sizes and cache growth to explain resident memory.
fn mem_log(msg: impl std::fmt::Display) {
    use std::io::Write;
    const PATH: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../.codebuddy/render-mem-debug.log"
    );
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(PATH)
    {
        let _ = writeln!(f, "{}", msg);
        let _ = f.flush();
    }
}

pub use drawing::AnnotationEdited;
pub use selection::{SelectionChanged, SelectionCommitted};

/// A click in Edit mode, routed to `PdfWindow` where sessions and panels live.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditPhase {
    Down,
    Move,
    Up,
}

#[derive(Clone, Debug)]
pub struct EditActionRequested {
    pub page: usize,
    pub x: f32,
    pub y: f32,
    pub tool: ToolKind,
    pub phase: EditPhase,
    /// Editable element hit by the cached per-page detector. `None` means the
    /// creation-mode fallback (or text selection for the selection tool).
    pub element: Option<arc_pdf_engine::PageElement>,
}

/// A link was activated in Read mode, routed to `PdfWindow` where external
/// URLs and in-page destinations are executed. Mirrors Swift
/// `ReadToolController.handleLinkIfNeeded` -> `LinkNavigationResult`.
#[derive(Clone, Debug)]
pub struct LinkActivated {
    pub target: arc_pdf_engine::LinkTarget,
}

/// A Fill & Sign gesture. `points` carries the inked path for a drawn
/// signature; other tools only use the down point and an empty path.
#[derive(Clone, Debug)]
pub struct FillSignActionRequested {
    pub page: usize,
    pub x: f32,
    pub y: f32,
    pub tool: ToolKind,
    pub phase: EditPhase,
    pub points: Vec<Vec2>,
}
use drawing::DrawingDraft;
use selection::SelectionState;

use crate::page_view::PageView;
use crate::tool_state::{ToolKind, ToolState, WorkMode};
use arc_pdf_model::{
    ContentGeneration, DocumentId, MarkupStyle, MarkupSubtype, PageId, Rect, Size as PdfSize, Vec2,
};
use arc_pdf_render::{
    Priority, RenderFlags, RenderKey, RenderRole, ScaleBucket, TileCoord, Viewport,
};
use arc_pdf_worker::{
    page_frame, strictly_visible_pages, visible_pages, whole_page_scale, EditCommand, PageFrame,
    PdfiumActor, PreviewCache, PreviewKey, RenderGuard, RenderScope, BOTTOM_INSET_PT, PAGE_MARGIN_PT,
};
use gpui::{
    canvas, div, fill, hsla, point, px, size, App, AppContext, BlendMode, Bounds, BoxShadow,
    ClickEvent, Context, Corners, CursorImage, CursorStyle, CustomCursor, CustomCursorSpec, Entity,
    EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement, MouseButton,
    MouseMoveEvent, ParentElement, PathBuilder, PinchEvent, Pixels, Render, ScrollDelta,
    ScrollEvent, ScrollHandle, StatefulInteractiveElement, Styled, Task, Window,
};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::NavigationEvent;

const ZOOM_MIN: f32 = 0.25;
const ZOOM_MAX: f32 = 8.0;
const WHEEL_ZOOM_STEP: f32 = 0.25;
/// Side breathing room used only in Fit Width mode. The shared page-frame
/// margin stays small for fixed zoom levels; Fit Width scales the page so
/// both sides keep this many PDF points of space.
const FIT_WIDTH_MARGIN_PT: f32 = 12.0;
/// pdfcraft `SIDE`: page fit width reserves 70 CSS px on each side.
const FIT_WIDTH_SIDE_PX: f32 = 70.0;
/// Slight overlap hides one-device-pixel seams between adjacent tile images.
const TILE_SEAM_OVERLAP_PX: f32 = 1.0;
const REMOVE_DELAY: Duration = Duration::from_millis(150);
/// Wheel scrolling is the highest-frequency input path. Defer expensive
/// high-resolution tile and annotation work until the view has been still for
/// this long; previews still render so the page is never blank.
const SCROLL_IDLE_DELAY: Duration = Duration::from_millis(140);
static NEXT_DOCUMENT_ID: AtomicU64 = AtomicU64::new(1);

const HIGHLIGHT_CURSOR_SVG: &[u8] = include_bytes!("../../../assets/svg/highlight_cursor.svg");
const UNDERLINE_CURSOR_SVG: &[u8] = include_bytes!("../../../assets/svg/underline_cursor.svg");
const SQUIGGLY_CURSOR_SVG: &[u8] = include_bytes!("../../../assets/svg/squiggly_cursor.svg");
const STRIKE_CURSOR_SVG: &[u8] = include_bytes!("../../../assets/svg/strike_cursor.svg");
const NOTE_CURSOR_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_note.svg");

/// Emitted when the strictly-visible page changes, used by the thumbnail panel.
pub struct VisiblePageChanged(pub usize);

/// Mirrors macOS `PDFViewController` observing `clipView.contentOffset`: the
/// window shows its transient bottom-right page indicator on any viewport
/// change, not only when the current page crosses to another index.
pub struct PageIndicatorRequested(pub usize);

/// Emitted when PageView entities (and their render guards) are released after
/// scrolling out of the prefetch band. Mirrors macOS `PageView.deinit`: the
/// owner can flush pending work before those page resources go away.
pub struct PageResourcesReleased(pub Vec<usize>);

/// A PDF page snapshot and its rect in PDF-view local coordinates.
///
/// Mirrors Swift `PagesTransitionCoordinator.SourcePage`: the image is the
/// existing page preview (no extra PDFium render) and the rect is converted
/// into the reader's coordinate space, where the Pages grid overlay lives.
#[derive(Clone)]
pub struct PageFlightSource {
    pub index: usize,
    pub image: Arc<gpui::RenderImage>,
    pub bounds: Bounds<Pixels>,
}

/// A read-mode ink annotation was dragged; the window commits the move on the
/// actor and reloads annotation layers.
#[derive(Clone, Copy, Debug)]
pub struct InkDragCommitted {
    pub page: PageId,
    pub index: usize,
    /// Page-local top-left delta in PDF points.
    pub dx: f32,
    pub dy: f32,
}

/// Emitted when an annotation is selected from the navigation list or layer.
#[derive(Clone, Copy, Debug)]
pub struct AnnotationSelected(pub crate::annotation_layer::AnnotationSelection);

/// Emitted when the reader clears its annotation selection, so the list can
/// mirror the page-side truth like Swift's `annotationSelectionDidChange`.
#[derive(Clone, Copy, Debug)]
pub struct AnnotationSelectionCleared;

/// Request to show or dismiss the annotation editing panel. `None` means the
/// current click did not hit an annotation, so the panel should be closed.
#[derive(Clone, Debug)]
pub struct AnnotationPanelRequested {
    pub annotation: Option<arc_pdf_engine::AnnotationSnapshot>,
    pub bounds: Option<Bounds<Pixels>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum CursorCacheKey {
    Markup {
        subtype: i32,
        color: u32,
    },
    Note {
        color: u32,
    },
    Brush {
        color: u32,
        alpha: u32,
        diameter_quarters: u32,
    },
}

pub struct PdfView {
    actor: PdfiumActor,
    document_id: DocumentId,
    page_sizes: Vec<PdfSize>,
    frames: Vec<PageFrame>,
    pages: HashMap<usize, Entity<PageView>>,
    viewport: Viewport,
    zoom: f32,
    fit_width: bool,
    /// Actual width of the center pane, set by the window each frame so
    /// fit-width survives sidebar/inspector toggles.
    layout_width: Option<f32>,
    /// Reading position to apply once fit-width zoom has been computed on the
    /// first rendered frame (macOS `restoreInitialReadingPosition`).
    pending_restore: Option<(usize, f32)>,
    scroll_handle: ScrollHandle,
    focus: FocusHandle,
    removal_task: Option<Task<()>>,
    /// True between a wheel event and the settle timer. While true the view
    /// renders previews but skips tiles/annotation APs, which would otherwise
    /// be re-queued for every wheel step and saturate PdfiumGate.
    scrolling: bool,
    scroll_generation: u64,
    scroll_idle_task: Option<Task<()>>,
    current_page: usize,
    content_generation: ContentGeneration,
    active_sessions: HashMap<usize, (u64, EditCommand)>,
    tool_state: ToolState,
    /// Mirrors ArcPDFKit `Document.isPagesViewActive`: while the page organizer
    /// panel is open the document view forces an arrow and skips hover/tools.
    pages_view_active: bool,
    /// In-flight handwritten signature points in page-view coordinates.
    fillsign_points: Vec<Vec2>,
    selected_annotation: Option<crate::annotation_layer::AnnotationSelection>,
    /// Page-view rect of the selected annotation, used for the dashed outline
    /// and to recompute the anchored panel bounds while scrolling.
    selected_annotation_rect: Option<Rect>,
    /// Document-scoped compressed preview cache, shared across all page views
    /// and their lifetimes. Keys encode scale/flags/generation (§5.3).
    preview_cache: PreviewCache,
    /// Per-page bucket to paint while the current bucket is incomplete.
    fallback_buckets: HashMap<usize, ScaleBucket>,
    /// Last tile resolution bucket, for zoom-transition diagnostics.
    last_tile_bucket: Option<ScaleBucket>,
    /// Last viewport/zoom dispatched to render requests; coalesces per-frame
    /// duplicate scroll updates without dropping genuine geometry changes.
    last_dispatch: Option<(Viewport, f32)>,
    /// Rendered annotation layers keyed by stable identity + scale bucket.
    /// A missing key means no layer; an `Arc<RenderImage>` is a bitmap layer.
    annotation_layers: HashMap<crate::annotation_layer::AnnotationLayerKey, Arc<gpui::RenderImage>>,
    annotation_rects: HashMap<crate::annotation_layer::AnnotationLayerKey, arc_pdf_model::Rect>,
    /// Vector presentation for ink and shapes. Shared snapshots are immutable;
    /// GPUI paths are rebuilt in `paint_state` for the current zoom.
    annotation_vector_layers: HashMap<
        crate::annotation_layer::AnnotationLayerKey,
        Arc<arc_pdf_engine::AnnotationVectorSnapshot>,
    >,
    pending_annotations: HashSet<crate::annotation_layer::AnnotationLayerKey>,
    pending_vector_annotations: HashSet<crate::annotation_layer::AnnotationLayerKey>,
    /// AP renders rejected by a guard or failed by the engine are not retried
    /// on every viewport frame; they are cleared on structural/generation change.
    failed_annotation_layers: HashSet<crate::annotation_layer::AnnotationLayerKey>,
    /// Markup/widget layers that must be composited with multiply (§5.6).
    multiply_annotations: HashSet<crate::annotation_layer::AnnotationLayerKey>,
    /// All annotations from the engine, indexed by page. Layers are created
    /// automatically for pages entering the prefetch band, matching Swift's
    /// `AnnotationCanvasView.renderPreviewIfNeeded` instead of waiting for a
    /// navigation-panel selection.
    annotation_snapshots: Vec<arc_pdf_engine::AnnotationSnapshot>,
    /// Clickable links (web links + /Link annotations) for pages already
    /// visited in the prefetch band. Drives read-mode hand cursor and click
    /// navigation without loading every page's text layer on document open.
    link_snapshots: Vec<arc_pdf_engine::LinkSnapshot>,
    linked_pages: HashSet<usize>,
    selection: SelectionState,
    /// Text hit-test result for the current hover position, drives I-beam.
    hover_text: bool,
    /// Hovered annotation in Read mode, drives cursor + dashed outline.
    read_hover: Option<read_hover::ReadHover>,
    /// Whether the current hover point is over a clickable link. Links take
    /// priority over annotation hover for the cursor (no dashed outline).
    link_hover: bool,
    /// Active ink-annotation move gesture in Read mode.
    ink_drag: Option<read_hover::InkDrag>,
    hover_token: u64,
    last_hover_point: Option<(usize, i32, i32)>,
    mark_style: MarkupStyle,
    /// Style snapshot used by pen/highlighter/shape tools.
    draw_color: (f32, f32, f32),
    draw_opacity: f32,
    draw_line_width: f32,
    /// Active text-markup subtype and colour for the custom icon cursor.
    markup_cursor: Option<MarkupSubtype>,
    markup_cursor_color: (f32, f32, f32),
    /// Registered custom cursor handles, keyed by visual parameters so a given
    /// tool appearance is registered only once.
    cursor_styles: HashMap<CursorCacheKey, CursorStyle>,
    /// Glyph placed by the sticker tool.
    stamp_text: String,
    /// In-flight gesture for drawing tools, erased during pan/ink/shape/eraser.
    drawing: DrawingDraft,
    /// Hovered editable element in Edit mode, drawn with a dashed outline.
    edit_hover: Option<edit::EditHover>,
    /// Persistent dashed outline for a selected vector path (macOS
    /// `VectorGraphicEditView` has no text/image session chrome of its own).
    edit_selection: Option<edit::EditHover>,
    /// Floating image shown during an Edit-mode image drag (Swift
    /// `ImageEditView.rendersImageContent`). Rect is top-left page space.
    image_drag_overlay: Option<(Arc<gpui::RenderImage>, PageId, Rect)>,
    /// Per-page Edit-mode detector cache, mirroring Swift's PageView-held
    /// `EditableElementDetector`. Requests are asynchronous and never block
    /// entering Edit mode.
    edit_elements: HashMap<PageId, Vec<arc_pdf_engine::PageElement>>,
    edit_elements_pending: HashSet<PageId>,
    /// Active text-editor chrome: dashed frame, left/right control points and
    /// the blinking caret owned by the view-side text session.
    edit_frame: Option<edit::TextEditFrame>,
    edit_caret_blink_token: u64,
    /// Finished ink strokes still shown as draft layers. Like Swift's
    /// `InkDrawingSession`, they stay out of the PDF until a commit boundary.
    draft_edits: Vec<arc_pdf_model::AnnotationEdit>,
    /// 1x1 opaque blue pixel stretched over selection rects. GPUI applies
    /// `element_blend_mode` only to painted images, not `paint_path`, so the
    /// multiply highlight must go through `paint_image` (§5.7).
    selection_tint: Arc<gpui::RenderImage>,
}

impl PdfView {
    pub fn new(actor: PdfiumActor, cx: &mut Context<Self>) -> Self {
        Self {
            actor,
            document_id: DocumentId(NEXT_DOCUMENT_ID.fetch_add(1, Ordering::Relaxed)),
            page_sizes: Vec::new(),
            frames: Vec::new(),
            pages: HashMap::new(),
            viewport: Viewport::new(Rect::new(0.0, 0.0, 0.0, 0.0)),
            zoom: 1.0,
            fit_width: true,
            layout_width: None,
            pending_restore: None,
            scroll_handle: ScrollHandle::new(),
            focus: cx.focus_handle(),
            removal_task: None,
            scrolling: false,
            scroll_generation: 0,
            scroll_idle_task: None,
            current_page: 0,
            content_generation: ContentGeneration::default(),
            active_sessions: HashMap::new(),
            tool_state: ToolState::default(),
            pages_view_active: false,
            fillsign_points: Vec::new(),
            selected_annotation: None,
            selected_annotation_rect: None,
            preview_cache: PreviewCache::new(),
            fallback_buckets: HashMap::new(),
            last_tile_bucket: None,
            last_dispatch: None,
            annotation_layers: HashMap::new(),
            annotation_rects: HashMap::new(),
            annotation_vector_layers: HashMap::new(),
            pending_annotations: HashSet::new(),
            pending_vector_annotations: HashSet::new(),
            failed_annotation_layers: HashSet::new(),
            multiply_annotations: HashSet::new(),
            annotation_snapshots: Vec::new(),
            link_snapshots: Vec::new(),
            linked_pages: HashSet::new(),
            selection: SelectionState::default(),
            hover_text: false,
            read_hover: None,
            link_hover: false,
            ink_drag: None,
            hover_token: 0,
            last_hover_point: None,
            mark_style: MarkupStyle::default(),
            draw_color: (0.0, 0.0, 0.0),
            draw_opacity: 1.0,
            draw_line_width: 2.0,
            markup_cursor: None,
            markup_cursor_color: (1.0, 0.84, 0.0),
            cursor_styles: HashMap::new(),
            stamp_text: "⭐".to_string(),
            drawing: DrawingDraft::None,
            edit_hover: None,
            edit_selection: None,
            image_drag_overlay: None,
            edit_elements: HashMap::new(),
            edit_elements_pending: HashSet::new(),
            edit_frame: None,
            edit_caret_blink_token: 0,
            draft_edits: Vec::new(),
            selection_tint: Arc::new(gpui::RenderImage::new([image::Frame::new({
                // A large solid tile avoids atlas edge sampling bleeding dark
                // padding into the highlighted rect when a 1x1 image is
                // stretched. Colour matches Arc-macOS `TextHighlightsView`:
                // NSColor(rgb: 0xa8d2fd), opaque.
                const SIZE: u32 = 256;
                let mut raw = vec![0u8; (SIZE * SIZE * 4) as usize];
                for pixel in raw.as_chunks_mut::<4>().0 {
                    // GPUI atlas byte order is BGRA: #A8D2FD, alpha 255.
                    pixel[0] = 0xfd; // B
                    pixel[1] = 0xd2; // G
                    pixel[2] = 0xa8; // R
                    pixel[3] = 0xff; // A
                }
                image::RgbaImage::from_raw(SIZE, SIZE, raw).expect("selection tint buffer")
            })])),
        }
    }

    /// Subscribe to visible page changes (called by PdfWindow after both entities exist).
    pub fn observe_navigation<E: EventEmitter<NavigationEvent>>(
        &mut self,
        navigation: &Entity<E>,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe(navigation, |this, _, event, cx| match event {
            NavigationEvent::SelectPage(index) => this.go_to_page(*index, cx),
            NavigationEvent::SelectPageWithOffset { page, y } => {
                this.go_to_page_with_offset(*page, *y, cx);
            }
            NavigationEvent::ToggleLayer { index, visible } => {
                let actor = this.actor.clone();
                let index = *index;
                let visible = *visible;
                cx.spawn(async move |_, _cx| {
                    actor.set_layer_visible(index, visible).await.ok();
                })
                .detach();
            }
            NavigationEvent::SearchHighlight { page, rect } => {
                this.go_to_search_hit(*page, *rect, cx);
            }
            NavigationEvent::SelectAnnotation {
                page,
                index,
                preserve_session,
                subtype,
                rect,
            } => {
                this.select_annotation(*page, *index, *preserve_session, cx);
                let alpha = this
                    .annotation_snapshots
                    .iter()
                    .find(|item| item.page.0 as usize == *page && item.index == *index)
                    .map_or(1.0, |item| item.alpha);
                this.request_annotation_layer(
                    crate::annotation_layer::AnnotationLayerSnapshot {
                        selection: crate::annotation_layer::AnnotationSelection {
                            page: PageId(*page as u32),
                            index: *index,
                        },
                        subtype: *subtype,
                        rect: *rect,
                        alpha,
                    },
                    cx,
                );
            }
        })
        .detach();
    }

    /// Select an annotation by stable identity. Selection is UI state only;
    /// `preserve_session` implements Swift's exception where a modifier-click
    /// keeps the active tool session intact.
    pub fn select_annotation(
        &mut self,
        page: usize,
        index: usize,
        preserve_session: bool,
        cx: &mut Context<Self>,
    ) {
        let selection = crate::annotation_layer::AnnotationSelection {
            page: PageId(page as u32),
            index,
        };
        self.selected_annotation = Some(selection);
        self.selected_annotation_rect = self
            .annotation_snapshots
            .iter()
            .find(|snapshot| snapshot.page == selection.page && snapshot.index == selection.index)
            .and_then(|snapshot| {
                self.page_size(selection.page.0 as usize)
                    .map(|size| annotation_view_rect(snapshot.rect, size.height))
            });
        if !preserve_session {
            // Selecting an annotation clears draft/selection residue before
            // any new tool session is started.
            self.tool_state.end_session();
            self.active_sessions.clear();
        }
        cx.emit(AnnotationSelected(
            crate::annotation_layer::AnnotationSelection {
                page: PageId(page as u32),
                index,
            },
        ));
        cx.notify();
    }

    /// Topmost annotation under a canvas position. Markup annotations use
    /// their quads when available; other subtypes use the annotation rect with
    /// a small tolerance. Iteration is reversed so the highest PDF z-order wins.
    pub(crate) fn hit_test_annotation(
        &self,
        position: gpui::Point<Pixels>,
    ) -> Option<arc_pdf_engine::AnnotationSnapshot> {
        let point = self.page_point_from_window(position)?;
        let height = self.page_size(point.page)?.height;
        const TOLERANCE: f32 = 3.0;
        for snapshot in self.annotation_snapshots.iter().rev() {
            if snapshot.page.0 as usize != point.page {
                continue;
            }
            let view_rect = annotation_view_rect(snapshot.rect, height);
            if rect_contains_point(view_rect, point.x, point.y, TOLERANCE) {
                return Some(snapshot.clone());
            }
            if matches!(
                snapshot.subtype,
                arc_pdf_engine::AnnotationSubtype::Highlight
                    | arc_pdf_engine::AnnotationSubtype::Underline
                    | arc_pdf_engine::AnnotationSubtype::Squiggly
                    | arc_pdf_engine::AnnotationSubtype::Strikeout
            ) {
                for quad in &snapshot.quads {
                    let xs = [quad[0], quad[2], quad[4], quad[6]];
                    let ys = [
                        height - quad[1],
                        height - quad[3],
                        height - quad[5],
                        height - quad[7],
                    ];
                    let min_x = xs.iter().copied().fold(f32::INFINITY, f32::min);
                    let max_x = xs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                    let min_y = ys.iter().copied().fold(f32::INFINITY, f32::min);
                    let max_y = ys.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                    if point.x >= min_x - TOLERANCE
                        && point.x <= max_x + TOLERANCE
                        && point.y >= min_y - TOLERANCE
                        && point.y <= max_y + TOLERANCE
                    {
                        return Some(snapshot.clone());
                    }
                }
            }
        }
        None
    }

    /// Bounds of a page-view annotation rect in the `pdf-center` coordinate
    /// space used by anchored panels. Recomputed on every render so panels
    /// follow scrolling and zooming without a separate event channel.
    pub fn annotation_bounds_in_view(
        &self,
        page: PageId,
        view_rect: Rect,
    ) -> Option<Bounds<Pixels>> {
        let frame = self.frames.get(page.0 as usize)?;
        let offset = self.scroll_handle.offset();
        let inset = self.horizontal_inset();
        Some(Bounds::new(
            point(
                px(inset
                    + (frame.rect.origin.x + view_rect.origin.x) * self.zoom
                    + offset.x.as_f32()),
                px((frame.rect.origin.y + view_rect.origin.y) * self.zoom + offset.y.as_f32()),
            ),
            size(
                px(view_rect.size.width * self.zoom),
                px(view_rect.size.height * self.zoom),
            ),
        ))
    }

    /// Current anchored bounds for an annotation snapshot. Used by the window
    /// on each render so the panel follows scrolling and zooming.
    pub fn annotation_bounds_for_snapshot(
        &self,
        snapshot: &arc_pdf_engine::AnnotationSnapshot,
    ) -> Option<Bounds<Pixels>> {
        let height = self.page_size(snapshot.page.0 as usize)?.height;
        self.annotation_bounds_in_view(snapshot.page, annotation_view_rect(snapshot.rect, height))
    }

    /// Emit the panel request for the current click. `None` closes any open
    /// annotation panel, matching macOS `dismissAllSelectionVisuals`.
    fn emit_annotation_panel(
        &mut self,
        annotation: Option<arc_pdf_engine::AnnotationSnapshot>,
        cx: &mut Context<Self>,
    ) {
        let bounds = annotation.as_ref().and_then(|snapshot| {
            let height = self.page_size(snapshot.page.0 as usize)?.height;
            self.annotation_bounds_in_view(
                snapshot.page,
                annotation_view_rect(snapshot.rect, height),
            )
        });
        cx.emit(AnnotationPanelRequested { annotation, bounds });
    }

    /// Clear the visual selection without emitting `AnnotationSelected`.
    fn clear_annotation_selection(&mut self, cx: &mut Context<Self>) {
        cx.emit(AnnotationSelectionCleared);
        self.selected_annotation = None;
        self.selected_annotation_rect = None;
    }

    /// Request one annotation layer for the current scale. Layer creation is
    /// idempotent: the `(page, index, scale bucket)` key prevents duplicate
    /// layers on repeated selection (§5.6). Bitmap subtypes rasterise the AP
    /// on the engine worker; ink and shapes snapshot their vector geometry and
    /// are drawn natively by GPUI.
    pub fn request_annotation_layer(
        &mut self,
        snapshot: crate::annotation_layer::AnnotationLayerSnapshot,
        cx: &mut Context<Self>,
    ) {
        use crate::annotation_layer::{AnnotationLayerKey, AnnotationRepresentation};
        let bucket = ScaleBucket::from_scale(self.zoom);
        let key = AnnotationLayerKey::new(snapshot.selection, bucket);
        let already_requested = self.annotation_layers.contains_key(&key)
            || self.annotation_rects.contains_key(&key)
            || self.annotation_vector_layers.contains_key(&key)
            || self.pending_annotations.contains(&key)
            || self.pending_vector_annotations.contains(&key)
            || self.failed_annotation_layers.contains(&key);
        if already_requested {
            return;
        }
        // Engine rectangles use PDF's bottom-left origin; the document view
        // uses top-left. Convert once so visibility checks and painting agree.
        let frame = self.frames.get(snapshot.selection.page.0 as usize).copied();
        let page_height = frame
            .map(|frame| frame.size_pt.height)
            .unwrap_or(snapshot.rect.origin.y + snapshot.rect.size.height);
        let in_visible = frame.is_some_and(|frame| self.viewport.visible.intersects(frame.rect));
        let view_rect = annotation_view_rect(snapshot.rect, page_height);
        let generation = self.content_generation;
        let actor = self.actor.clone();
        let view = cx.entity().downgrade();

        // Ink is always vector: the eraser edits its stroke geometry live.
        // Highlighter ink is composited with Multiply at paint time, using
        // the same vector path with GPUI's patched path blend support.
        if AnnotationRepresentation::for_subtype(snapshot.subtype, false)
            == AnnotationRepresentation::Vector
        {
            self.pending_vector_annotations.insert(key);
            cx.spawn(async move |_, cx| {
                let result = actor
                    .annotation_geometry(snapshot.selection.page, snapshot.selection.index)
                    .await;
                let geometry = match result {
                    Ok(Ok(Some(geometry))) => Some(geometry),
                    _ => None,
                };
                if let Some(view) = view.upgrade() {
                    cx.update_entity(&view, |view: &mut Self, cx| {
                        view.pending_vector_annotations.remove(&key);
                        if view.content_generation != generation {
                            return;
                        }
                        if let Some(geometry) = geometry {
                            log::debug!(
                                "[Render][Annotation] vector ready page={} index={} subtype={:?}",
                                snapshot.selection.page.0,
                                snapshot.selection.index,
                                snapshot.subtype
                            );
                            view.annotation_vector_layers
                                .insert(key, Arc::new(geometry));
                            view.failed_annotation_layers.remove(&key);
                            cx.notify();
                        } else {
                            log::debug!(
                                "[Render][Annotation] vector failed page={} index={} subtype={:?}",
                                snapshot.selection.page.0,
                                snapshot.selection.index,
                                snapshot.subtype
                            );
                            view.failed_annotation_layers.insert(key);
                        }
                    });
                }
            })
            .detach();
            return;
        }

        self.pending_annotations.insert(key);
        if crate::annotation_layer::uses_multiply_blend(snapshot.subtype) {
            self.multiply_annotations.insert(key);
        }
        let annotation_key = RenderKey {
            document: self.document_id,
            page: snapshot.selection.page,
            role: RenderRole::Annotation,
            tile: Some(TileCoord {
                col: snapshot.selection.index as i32,
                row: -1,
            }),
            bucket,
            generation,
            flags: RenderFlags::default(),
        };
        // Render every AP annotation on a visible page, not only the ones
        // whose rect currently intersects the viewport. The page-level
        // visibility filter above already bounds the work, and Swift's
        // `renderPreviewIfNeeded` likewise refreshes all page annotations.
        // Using a tile-shaped guard here drops annotations below the fold and
        // they never reappear reliably when scrolled into view.
        let guard = RenderGuard::for_preview(
            annotation_key,
            if in_visible {
                Priority::Preview
            } else {
                Priority::Prefetch
            },
            if in_visible {
                RenderScope::VisiblePreview
            } else {
                RenderScope::PrefetchPreview
            },
            true,
        );
        guard.set_generation(generation);
        if let Some(frame) = self.frames.get(snapshot.selection.page.0 as usize) {
            let local = self.local_viewport(&self.viewport, frame);
            guard.publish_viewport(
                &local,
                arc_pdf_model::Rect::new(0.0, 0.0, frame.size_pt.width, frame.size_pt.height),
                frame.size_pt.height,
            );
        }
        cx.spawn(async move |_, cx| {
            let result = actor
                .render_annotation(
                    snapshot.selection.page,
                    snapshot.selection.index,
                    bucket.scale(),
                    guard.clone(),
                )
                .await;
            let raster = match result {
                Ok(Ok(Some(raster))) if guard.can_render_in_region(generation) => Some(raster),
                _ => None,
            };
            if let Some(view) = view.upgrade() {
                cx.update_entity(&view, |view: &mut Self, cx| {
                    view.pending_annotations.remove(&key);
                    if view.content_generation != generation {
                        return;
                    }
                    if let Some(raster) = raster {
                        log::debug!(
                            "[Render][Annotation] AP ready page={} index={} subtype={:?} size={}x{}",
                            snapshot.selection.page.0,
                            snapshot.selection.index,
                            snapshot.subtype,
                            raster.width,
                            raster.height
                        );
                        view.annotation_layers
                            .insert(key, crate::page_view::image_from_raster(&raster));
                        view.annotation_rects.insert(key, view_rect);
                        view.failed_annotation_layers.remove(&key);
                        cx.notify();
                    } else {
                        log::debug!(
                            "[Render][Annotation] AP failed page={} index={} subtype={:?}",
                            snapshot.selection.page.0,
                            snapshot.selection.index,
                            snapshot.subtype
                        );
                        view.failed_annotation_layers.insert(key);
                    }
                });
            }
        })
        .detach();
    }

    /// Install a draft annotation layer. Drafts are always vector (§5.6): their
    /// geometry comes from the active tool's live points, never from a raster,
    /// and the same key discipline keeps repeated installs idempotent.
    pub fn set_draft_annotation_layer(
        &mut self,
        selection: crate::annotation_layer::AnnotationSelection,
        snapshot: arc_pdf_engine::AnnotationVectorSnapshot,
        cx: &mut Context<Self>,
    ) {
        let key = crate::annotation_layer::AnnotationLayerKey::new(
            selection,
            ScaleBucket::from_scale(self.zoom),
        );
        if self.annotation_vector_layers.contains_key(&key) {
            return;
        }
        self.annotation_vector_layers
            .insert(key, Arc::new(snapshot));
        cx.notify();
    }

    /// Scroll to the top of a page (Swift `PDFView.go(pageIndex:)`).
    pub fn go_to_page(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.frames.len() {
            return;
        }
        let top_pt = self.frames[index].rect.origin.y;
        self.scroll_handle
            .set_offset(point(px(0.), px(-top_pt * self.zoom)));
        cx.emit(PageIndicatorRequested(index));
        cx.notify();
    }

    pub fn go_to_page_with_offset(&mut self, index: usize, offset: f32, cx: &mut Context<Self>) {
        if index >= self.frames.len() {
            return;
        }
        let frame = self.frames[index];
        let top_pt = frame.rect.origin.y;
        // Swift `go(pageIndex:offset:)` measures offset from the page bottom.
        let scroll_pt = top_pt + frame.rect.size.height - offset.max(0.0);
        self.scroll_handle
            .set_offset(point(px(0.), px(-scroll_pt * self.zoom)));
        cx.emit(PageIndicatorRequested(index));
        cx.notify();
    }

    /// Schedule a reading position to restore on the first frame where the
    /// fit-width zoom is known (macOS `restoreInitialReadingPosition`).
    pub fn restore_reading_position(&mut self, index: usize, offset: f32, cx: &mut Context<Self>) {
        self.pending_restore = Some((index, offset));
        cx.notify();
    }

    pub fn go_to_search_hit(
        &mut self,
        index: usize,
        rect: arc_pdf_model::Rect,
        cx: &mut Context<Self>,
    ) {
        if index >= self.frames.len() {
            return;
        }
        let frame = self.frames[index];
        let scroll_pt = frame.rect.origin.y + rect.origin.y;
        self.scroll_handle
            .set_offset(point(px(0.), px(-scroll_pt * self.zoom)));
        cx.emit(PageIndicatorRequested(index));
        cx.notify();
    }

    /// The scroll handle of the PDF viewport, used by the overlay scrollbar.
    pub fn scroll_handle(&self) -> &gpui::ScrollHandle {
        &self.scroll_handle
    }

    pub fn page_count(&self) -> usize {
        self.frames.len()
    }

    pub fn page_size(&self, index: usize) -> Option<PdfSize> {
        self.frames.get(index).map(|frame| frame.size_pt)
    }

    pub fn document_id(&self) -> DocumentId {
        self.document_id
    }

    /// Snapshots for `PagesTransitionCoordinator.playShow/playDismiss`.
    ///
    /// Uses the page preview already rendered for the reader, so entering Pages
    /// never triggers another PDFium render. Frames are in reader-local space,
    /// already adjusted for zoom and the current scroll viewport.
    pub fn visible_page_flight_sources(&self, cx: &App) -> Vec<PageFlightSource> {
        strictly_visible_pages(&self.frames, &self.viewport)
            .into_iter()
            .filter_map(|index| {
                let image = self.pages.get(&index)?.read(cx).preview()?.0.clone();
                Some(PageFlightSource {
                    index,
                    image,
                    bounds: self.page_bounds_in_view(index)?,
                })
            })
            .collect()
    }

    /// Visible page rects without requiring a preview. Used as the fallback
    /// source when the Pages transition can borrow a cached thumbnail instead.
    pub fn visible_page_bounds(&self) -> Vec<(usize, Bounds<Pixels>)> {
        strictly_visible_pages(&self.frames, &self.viewport)
            .into_iter()
            .filter_map(|index| Some((index, self.page_bounds_in_view(index)?)))
            .collect()
    }

    /// Visible bounds of the current page in the reader's local coordinates.
    /// Used by the PageView-style bookmark corner overlay.
    pub fn current_page_bounds_in_view(&self) -> Option<Bounds<Pixels>> {
        self.page_bounds_in_view(self.current_page)
    }

    fn page_bounds_in_view(&self, index: usize) -> Option<Bounds<Pixels>> {
        let frame = self.frames.get(index)?;
        let origin = self.viewport.visible.origin;
        let zoom = self.zoom;
        Some(Bounds {
            origin: point(
                px((frame.rect.origin.x - origin.x) * zoom),
                px((frame.rect.origin.y - origin.y) * zoom),
            ),
            size: size(
                px(frame.rect.size.width * zoom),
                px(frame.rect.size.height * zoom),
            ),
        })
    }

    pub fn current_page(&self) -> usize {
        self.current_page
    }

    /// Current reading position: (page index, offset from that page's top in
    /// PDF points). Mirrors macOS `PDFView.saveReadingPosition`, which stores
    /// the first visible page plus the page-relative y offset. Uses the scroll
    /// offset directly so it can be called without a `Window`.
    pub fn reading_position(&self) -> (usize, f32) {
        if self.frames.is_empty() {
            return (0, 0.0);
        }
        let doc_top = -self.scroll_handle.offset().y.as_f32() / self.zoom;
        let mut index = 0usize;
        for (i, frame) in self.frames.iter().enumerate() {
            if frame.rect.origin.y + frame.rect.size.height > doc_top {
                index = i;
                break;
            }
            index = i;
        }
        let frame = self.frames[index];
        let y_offset = (doc_top - frame.rect.origin.y).clamp(0.0, frame.rect.size.height);
        (index, y_offset)
    }

    pub fn set_document(&mut self, sizes: Vec<PdfSize>, cx: &mut Context<Self>) {
        self.page_sizes = sizes;
        self.rebuild_frames();
        self.last_dispatch = None;
        self.fallback_buckets.clear();
        self.last_tile_bucket = None;
        self.pending_annotations.clear();
        self.pending_vector_annotations.clear();
        self.failed_annotation_layers.clear();
        self.link_snapshots.clear();
        self.linked_pages.clear();
        // The annotation scan now pre-checks /Annots with the macOS subtype
        // mask, so only pages that really display annotations reach
        // FPDF_LoadPage. This also populates visible annotation layers.
        self.load_annotations(cx);
        self.load_links(cx);
        cx.notify();
    }

    /// Rebuild annotation layers after an undo/redo that changes the
    /// annotation set. Page previews/tiles are untouched: Swift's
    /// `refreshAnnotsList` / `annotationRestored` / `annotationRemoved` only
    /// rebuild annotation layers, never page content.
    /// Refresh a single annotation after an incremental edit (e.g. moving an
    /// ink stroke). Only this annotation's caches are dropped and re-requested,
    /// so the other annotations never flicker out during the async reload.
    /// After an ink move is committed, sync only the annotation's metadata
    /// (rect for hit-testing / panel anchoring). The vector layer was already
    /// translated in place during the drag, so it stays exactly where the user
    /// dropped it — no layer rebuild, hence no flash.
    pub fn sync_annotation_rect_after_move(
        &mut self,
        page: PageId,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        use crate::annotation_layer::AnnotationSelection;
        let actor = self.actor.clone();
        let view = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = actor.annotation_snapshot_at(page, index).await;
            if let Some(view) = view.upgrade() {
                cx.update_entity(&view, |view: &mut Self, cx| {
                    if let Ok(Ok(Some(snapshot))) = result {
                        let height = view
                            .page_sizes
                            .get(page.0 as usize)
                            .map(|s| s.height)
                            .unwrap_or(0.0);
                        let view_rect = annotation_view_rect(snapshot.rect, height);
                        let selection = AnnotationSelection { page, index };
                        // Update every cached rect (one per scale bucket) to the
                        // committed position; keep vector geometry untouched.
                        let rect_keys: Vec<_> = view
                            .annotation_rects
                            .keys()
                            .filter(|key| key.selection == selection)
                            .copied()
                            .collect();
                        for key in rect_keys {
                            view.annotation_rects.insert(key, view_rect);
                        }
                        if view.selected_annotation == Some(selection) {
                            view.selected_annotation_rect = Some(view_rect);
                        }
                        if let Some(existing) = view
                            .annotation_snapshots
                            .iter_mut()
                            .find(|item| item.page == page && item.index == index)
                        {
                            *existing = snapshot;
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn reload_annotations(&mut self, cx: &mut Context<Self>) {
        self.annotation_layers.clear();
        self.selected_annotation_rect = None;
        self.annotation_rects.clear();
        self.annotation_vector_layers.clear();
        self.pending_annotations.clear();
        self.pending_vector_annotations.clear();
        self.failed_annotation_layers.clear();
        self.multiply_annotations.clear();
        self.load_annotations(cx);
        cx.notify();
    }

    /// Read the document's annotation list on the engine actor and request
    /// layers for pages already in the prefetch band. Mirrors Swift's layout-
    /// driven `renderPreviewIfNeeded`, so annotations appear without requiring
    /// a navigation-panel click.
    fn load_annotations(&mut self, cx: &mut Context<Self>) {
        let actor = self.actor.clone();
        let generation = self.content_generation;
        let view = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = actor.annotations().await;
            if let Some(view) = view.upgrade() {
                cx.update_entity(&view, |view: &mut Self, cx| {
                    if view.content_generation != generation {
                        return;
                    }
                    if let Ok(Ok(items)) = result {
                        view.annotation_snapshots = items;
                        view.request_visible_annotation_layers(cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Load clickable links only for pages entering the prefetch band.
    /// Web-link detection calls `FPDFLink_LoadWebLinks`, which loads a page's
    /// text layer; scanning the whole document on open reparsed every page and
    /// was the source of the multi-gigabyte open-time memory spike.
    fn load_links(&mut self, cx: &mut Context<Self>) {
        let pages: Vec<usize> = visible_pages(&self.frames, &self.viewport)
            .into_iter()
            .filter(|index| !self.linked_pages.contains(index))
            .collect();
        if pages.is_empty() {
            return;
        }
        for index in &pages {
            self.linked_pages.insert(*index);
        }
        mem_log(format!(
            "[links] request pages={:?} generation={:?}",
            pages, self.content_generation
        ));
        let actor = self.actor.clone();
        let generation = self.content_generation;
        let view = cx.entity().downgrade();
        let page_ids: Vec<PageId> = pages
            .iter()
            .map(|index| PageId(*index as u32))
            .collect();
        cx.spawn(async move |_, cx| {
            let result = actor.links(page_ids).await;
            if let Some(view) = view.upgrade() {
                cx.update_entity(&view, |view: &mut Self, cx| {
                    if view.content_generation != generation {
                        return;
                    }
                    if let Ok(Ok(items)) = result {
                        view.link_snapshots
                            .retain(|link| !pages.contains(&(link.page.0 as usize)));
                        view.link_snapshots.extend(items);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Request layers only for annotations on strictly visible pages.
    /// Rasterising annotations across the whole prefetch band can saturate the
    /// single PDFium gate during scrolling. The per-layer key is idempotent.
    fn request_visible_annotation_layers(&mut self, cx: &mut Context<Self>) {
        let wanted: HashSet<usize> = strictly_visible_pages(&self.frames, &self.viewport)
            .into_iter()
            .collect();
        let pending: Vec<_> = self
            .annotation_snapshots
            .iter()
            .filter(|item| wanted.contains(&(item.page.0 as usize)))
            .map(|item| crate::annotation_layer::AnnotationLayerSnapshot {
                selection: crate::annotation_layer::AnnotationSelection {
                    page: item.page,
                    index: item.index,
                },
                subtype: item.subtype,
                rect: item.rect,
                alpha: item.alpha,
            })
            .collect();
        log::debug!(
            "[Render][Scroll] annotation request pages={:?} candidates={} pending={}",
            wanted,
            self.annotation_snapshots.len(),
            pending.len()
        );
        for snapshot in pending {
            self.request_annotation_layer(snapshot, cx);
        }
    }

    pub fn content_generation(&self) -> ContentGeneration {
        self.content_generation
    }

    /// Replace the content generation snapshot after a committed edit. Cached
    /// pixels from older generations are dropped before new requests enqueue.
    /// Refresh the content generation after an Edit-mode object change.
    /// Show the dashed outline of an object being dragged. This is a paint
    /// state only: the actor is not touched until mouse-up, so dragging never
    /// invalidates the page's render generation.
    pub fn set_edit_selection_rect(
        &mut self,
        page: arc_pdf_model::PageId,
        rect: Rect,
        cx: &mut Context<Self>,
    ) {
        let hover = edit::EditHover {
            page,
            rect,
            kind: edit::EditHoverKind::Vector,
        };
        if self.edit_selection.as_ref() != Some(&hover) {
            self.edit_selection = Some(hover);
            cx.notify();
        }
    }

    /// Install or clear the floating image shown during an Edit-mode image
    /// drag. `rect` is top-left page space; `None` removes the overlay.
    pub fn set_image_drag_overlay(
        &mut self,
        overlay: Option<(Arc<gpui::RenderImage>, PageId, Rect)>,
        cx: &mut Context<Self>,
    ) {
        self.image_drag_overlay = overlay;
        cx.notify();
    }

    pub fn begin_content_reload(&self, cx: &mut Context<Self>) {
        let actor = self.actor.clone();
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(snapshot)) = actor.edit_snapshot().await else {
                return;
            };
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |view: &mut Self, cx| {
                    view.set_content_generation(snapshot.content_generation, cx);
                });
            }
        })
        .detach();
    }

    pub fn set_content_generation(
        &mut self,
        generation: ContentGeneration,
        cx: &mut Context<Self>,
    ) {
        if generation == self.content_generation {
            return;
        }
        let previous_generation = self.content_generation;
        self.content_generation = generation;
        arc_pdf_worker::PdfiumGate::cancel_generation(previous_generation);
        self.last_dispatch = None;
        self.preview_cache.retain_generation(generation);
        self.fallback_buckets.clear();
        self.last_tile_bucket = None;
        self.annotation_layers.clear();
        self.edit_elements.clear();
        self.edit_elements_pending.clear();
        self.selected_annotation_rect = None;
        self.annotation_rects.clear();
        self.annotation_vector_layers.clear();
        self.pending_annotations.clear();
        self.pending_vector_annotations.clear();
        self.failed_annotation_layers.clear();
        self.multiply_annotations.clear();
        self.link_snapshots.clear();
        self.linked_pages.clear();
        for page in self.pages.values() {
            page.update(cx, |page, _| page.invalidate_generation(generation));
        }
        // Reload with the mask-based scan so visible pages get their
        // annotation layers back after the generation invalidation above.
        self.load_annotations(cx);
        self.load_links(cx);
        cx.notify();
    }

    /// Apply a generation produced by an in-place text preview.
    ///
    /// `set_content_generation` is the structural path: it cancels in-flight
    /// work and drops preview/tile/annotation caches. A text keystroke is not
    /// structural — PDFium rewrote the paragraph in place and macOS only
    /// invalidates the tiles intersecting its dirty rect. Here we re-key the
    /// retained pixels to the new generation, drop just the edited paragraph's
    /// tiles, and force one viewport pass so those tiles are re-requested.
    pub fn apply_text_edit_generation(
        &mut self,
        generation: ContentGeneration,
        cx: &mut Context<Self>,
    ) {
        let dirty_page = self.edit_frame.as_ref().map(|frame| frame.page.0 as usize);
        let dirty_rect = self.edit_frame.as_ref().map(|frame| {
            let rect = frame.rect;
            // Cover glyph advances and descenders just outside the measured box.
            Rect::new(
                rect.origin.x - 4.0,
                rect.origin.y - 4.0,
                rect.size.width + 8.0,
                rect.size.height + 8.0,
            )
        });
        self.apply_local_generation(generation, dirty_page, dirty_rect, cx);
    }

    /// Apply a new content generation while keeping every page's cached tiles
    /// and preview except those intersecting `dirty_rect` on `dirty_page`.
    /// Mirrors Swift `PageView.invalidateContentViewRect`: only the affected
    /// tiles are re-rendered, so structural edits that touch a small region
    /// (text keystrokes, detached image objects) never flash the whole page.
    pub fn apply_local_generation(
        &mut self,
        generation: ContentGeneration,
        dirty_page: Option<usize>,
        dirty_rect: Option<Rect>,
        cx: &mut Context<Self>,
    ) {
        let previous = self.content_generation;
        if generation == previous {
            return;
        }
        self.content_generation = generation;
        self.link_snapshots.clear();
        self.linked_pages.clear();
        self.load_links(cx);
        // The dirty page's retained preview still depicts the object at its
        // old position (e.g. A after an A→B move). Reusing it would flash that
        // stale image, so drop it and re-render; re-key every other page.
        if let Some(page_index) = dirty_page {
            self.preview_cache.rekey_generation_except_page(
                previous,
                generation,
                PageId(page_index as u32),
            );
        } else {
            self.preview_cache.rekey_generation(previous, generation);
        }

        log::debug!(
            "[Render][Edit] local tile invalidation page={:?} rect={:?} generation {:?}->{:?}",
            dirty_page,
            dirty_rect,
            previous,
            generation
        );
        for (index, entity) in &self.pages {
            let is_dirty = Some(*index) == dirty_page;
            let page_rect = if is_dirty { dirty_rect } else { None };
            entity.update(cx, |page, _| {
                if is_dirty {
                    // Drop the stale full-page preview for the moved object;
                    // a fresh one is rendered from the updated page.
                    page.rekey_generation_without_preview(generation);
                } else {
                    page.rekey_generation(generation);
                }
                if let Some(rect) = page_rect {
                    page.invalidate_region(rect);
                }
            });
        }
        // An object edit changes which elements exist and where. Mirrors
        // Swift's `.imageObjectDidChange`: drop the dirty page's editable
        // element cache so the detector re-scans and hover/click hit the new
        // position, and clear any stale hover/selection outline left at the
        // old position.
        if let Some(page_index) = dirty_page {
            let page_id = PageId(page_index as u32);
            self.edit_elements.remove(&page_id);
            self.edit_elements_pending.remove(&page_id);
            if self.edit_hover.as_ref().is_some_and(|h| h.page == page_id)
                || self.edit_selection.as_ref().is_some_and(|h| h.page == page_id)
            {
                self.edit_hover = None;
                self.edit_selection = None;
            }
        }
        // The viewport/zoom did not change, so the coalescing key would skip
        // tile re-requests. Force the next render pass to rebuild them.
        self.last_dispatch = None;
        cx.notify();
    }

    /// Register or replace the active edit session for a page. At most one
    /// page owns a non-empty session at a time, matching Swift `PageView`.
    pub fn set_active_session(&mut self, page: usize, id: u64, command: EditCommand) {
        if command.is_empty() {
            self.active_sessions.remove(&page);
            return;
        }
        // The previous slot must be committed by the caller before this call;
        // clearing here prevents accidental double-commit of a stale id.
        self.active_sessions.clear();
        self.active_sessions.insert(page, (id, command));
    }

    /// Remove a session slot after its commit or cancel completed.
    pub fn clear_active_session(&mut self, page: usize) {
        self.active_sessions.remove(&page);
    }

    /// Active-session provider used by the save path. All non-empty sessions
    /// are returned, not just visible pages: a page can be edited and then
    /// scrolled out before save, and dropping it here would lose that edit
    /// (the same failure macOS avoids by capturing sessions on `PageView.deinit`).
    pub fn commit_data(&self) -> Vec<(u64, EditCommand)> {
        self.active_sessions
            .iter()
            .filter(|(_, (_, command))| !command.is_empty())
            .map(|(_, (id, command))| (*id, command.clone()))
            .collect()
    }

    /// Drain all active sessions for a commit-all pass, including pages that
    /// have scrolled out of the viewport but not yet been committed.
    pub fn active_sessions_for_commit(&mut self) -> Vec<(u64, EditCommand)> {
        let drained: Vec<(usize, (u64, EditCommand))> = self
            .active_sessions
            .iter()
            .filter(|(_, (_, command))| !command.is_empty())
            .map(|(page, entry)| (*page, entry.clone()))
            .collect();
        for (page, _) in &drained {
            self.active_sessions.remove(page);
        }
        drained.into_iter().map(|(_, entry)| entry).collect()
    }

    pub fn work_mode(&self) -> WorkMode {
        self.tool_state.mode()
    }

    pub fn active_tool(&self) -> ToolKind {
        self.tool_state.tool()
    }

    /// Resolve the active tool into a registered custom cursor style.
    /// Falling back to `None` keeps GPUI's ordinary `CursorStyle` behaviour.
    fn custom_cursor_style(&mut self) -> Option<CursorStyle> {
        if self.pages_view_active || self.ink_drag.is_some() {
            return None;
        }
        let key = match self.tool_state.tool() {
            ToolKind::InkPen | ToolKind::InkHighlighter => {
                let diameter = (self.draw_line_width * self.zoom).clamp(1.0, 96.0);
                CursorCacheKey::Brush {
                    color: color_bits(self.draw_color),
                    alpha: (self.draw_opacity.clamp(0.0, 1.0) * 255.0).round() as u32,
                    diameter_quarters: (diameter * 4.0).round() as u32,
                }
            }
            ToolKind::StickyNote => CursorCacheKey::Note {
                color: color_bits((1.0, 1.0, 0.0)),
            },
            ToolKind::TextSelect => self.markup_cursor.map(|subtype| CursorCacheKey::Markup {
                subtype: subtype.as_raw(),
                color: color_bits(self.markup_cursor_color),
            })?,
            _ => return None,
        };
        self.cursor_style(key)
    }

    fn cursor_style(&mut self, key: CursorCacheKey) -> Option<CursorStyle> {
        if let Some(style) = self.cursor_styles.get(&key) {
            return Some(*style);
        }
        let spec = match key {
            CursorCacheKey::Markup { subtype, color } => {
                let svg = match subtype {
                    raw if raw == MarkupSubtype::Highlight.as_raw() => HIGHLIGHT_CURSOR_SVG,
                    raw if raw == MarkupSubtype::Underline.as_raw() => UNDERLINE_CURSOR_SVG,
                    raw if raw == MarkupSubtype::Squiggly.as_raw() => SQUIGGLY_CURSOR_SVG,
                    raw if raw == MarkupSubtype::Strikeout.as_raw() => STRIKE_CURSOR_SVG,
                    _ => return None,
                };
                let tinted = String::from_utf8_lossy(svg)
                    .replace("#FF9A2E", &hex_color(color_from_bits(color)));
                cursor_spec(tinted.as_bytes(), 20.0)?
            }
            CursorCacheKey::Note { color } => {
                let tinted = String::from_utf8_lossy(NOTE_CURSOR_SVG).replace(
                    "fill=\"none\"",
                    &format!("fill=\"{}\"", hex_color(color_from_bits(color))),
                );
                cursor_spec(tinted.as_bytes(), 20.0)?
            }
            CursorCacheKey::Brush {
                color,
                alpha,
                diameter_quarters,
            } => {
                let diameter = diameter_quarters as f32 / 4.0;
                let display = (diameter + 4.0).clamp(16.0, 128.0);
                let center = display / 2.0;
                let radius = diameter / 2.0;
                let (r, g, b) = color_from_bits(color);
                let a = alpha as f32 / 255.0;
                let svg = format!(
                    "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{display}\" height=\"{display}\" viewBox=\"0 0 {display} {display}\">\
                     <circle cx=\"{center}\" cy=\"{center}\" r=\"{radius}\" fill=\"rgba({r255},{g255},{b255},{a})\" stroke=\"white\" stroke-width=\"4\"/>\
                     <circle cx=\"{center}\" cy=\"{center}\" r=\"{radius}\" fill=\"none\" stroke=\"black\" stroke-width=\"1.25\"/>\
                     </svg>",
                    r255 = (r * 255.0).round() as u32,
                    g255 = (g * 255.0).round() as u32,
                    b255 = (b * 255.0).round() as u32,
                );
                cursor_spec(svg.as_bytes(), display)?
            }
        };
        let style = CursorStyle::Custom(CustomCursor::register(spec));
        self.cursor_styles.insert(key, style);
        Some(style)
    }

    /// Set the active text-markup cursor. `None` restores the ordinary tool
    /// cursor while keeping the last colour for the sticky-note cursor.
    pub fn set_markup_cursor(
        &mut self,
        subtype: Option<MarkupSubtype>,
        color: (f32, f32, f32),
        cx: &mut Context<Self>,
    ) {
        self.markup_cursor = subtype;
        self.markup_cursor_color = color;
        cx.notify();
    }

    /// Begin a tool session, replacing the previous one. The session id must
    /// come from `PdfiumActor::begin_session` before calling this.
    pub fn begin_tool_session(&mut self, page: usize, id: u64, command: EditCommand) {
        self.set_active_session(page, id, command.clone());
        self.tool_state
            .begin_session(PageId(page as u32), id, command);
    }

    /// macOS `Document.isPagesViewActive`: freezes hover detection and tool
    /// cursors while the page organizer panel owns the document surface.
    pub fn set_pages_view_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.pages_view_active == active {
            return;
        }
        self.pages_view_active = active;
        if active {
            self.hover_text = false;
            self.last_hover_point = None;
        }
        cx.notify();
    }

    /// Run the tool-switch transaction. Non-empty sessions are committed by
    /// the caller; empty ones only need cleanup.
    pub fn switch_tool(
        &mut self,
        mode: WorkMode,
        tool: ToolKind,
    ) -> (crate::tool_state::SwitchReceipt, Vec<(u64, EditCommand)>) {
        let (receipt, commit) = self.tool_state.switch_tool(mode, tool);
        self.edit_selection = None;
        if tool != ToolKind::TextSelect {
            self.markup_cursor = None;
        }
        let sessions = commit
            .into_iter()
            .map(|session| (session.id, session.command))
            .collect();
        self.active_sessions.clear();
        (receipt, sessions)
    }

    /// End the current session (ESC path) and return its snapshot for cancel
    /// or commit handling by the caller.
    pub fn end_tool_session(&mut self) -> Option<(u64, EditCommand)> {
        self.tool_state
            .escape()
            .map(|session| (session.id, session.command))
    }

    /// Override the width used for fit-width calculations. The window calls
    /// this with the center pane width, which differs from the window width
    /// when the sidebar or inspector is open.
    pub fn set_layout_width(&mut self, width: f32) {
        self.layout_width = if width > 0.0 { Some(width) } else { None };
    }

    /// Fit the widest page to the viewport width. pdfcraft reserves `SIDE`
    /// CSS pixels on each side before dividing by the page width:
    /// `(viewport_w - 2 * SIDE) / page_w`. Reusing the old content-width
    /// divisor made the initial zoom a few percent too high, which pushed an
    /// A4 page past the 4096 texture threshold and into backdrop+tiles.
    pub fn set_viewport_width(&mut self, width_pt: f32, cx: &mut Context<Self>) {
        if !self.fit_width || width_pt <= 0.0 || self.frames.is_empty() {
            return;
        }
        let page_width_pt = self
            .frames
            .iter()
            .map(|frame| frame.size_pt.width)
            .fold(1.0f32, f32::max);
        let available = (width_pt - 2.0 * FIT_WIDTH_SIDE_PX).max(1.0);
        let target = available / page_width_pt;
        mem_log(format!(
            "[fit] viewport={:.1} available={:.1} page_w={:.1} zoom={:.4}",
            width_pt, available, page_width_pt, target
        ));
        if (target - self.zoom).abs() > 0.0001 {
            let old_zoom = self.zoom;
            let new_zoom = target.clamp(ZOOM_MIN, ZOOM_MAX);
            // Keep the document point at the top of the viewport fixed while
            // the center pane width changes (sidebar/AI panel toggle, window
            // resize). The visible document Y is -offset.y / zoom, so scaling
            // offset.y by the same factor keeps it unchanged. Without this,
            // fit-width recomputes zoom but leaves the pixel offset intact and
            // the page visibly jumps up/down.
            let offset = self.scroll_handle.offset();
            let scale = new_zoom / old_zoom;
            // Fit-width keeps the content horizontally centered, so the
            // document point under the viewport's top-left is -offset / zoom.
            // Scale both axes by the same factor; otherwise repeated
            // sidebar toggles accumulate a horizontal drift (page slides
            // right) because the pixel offset stays while zoom changes.
            let preserved_x = offset.x.as_f32() * scale;
            let preserved_y = offset.y.as_f32() * scale;
            self.zoom = new_zoom;
            self.scroll_handle.set_offset(gpui::point(
                px(preserved_x),
                px(preserved_y),
            ));
            cx.notify();
        }
    }

    /// Fit Page: leave fit-width mode and reset magnification to 1.0.
    /// Mirrors Swift `zoomToFitPage`.
    pub fn set_fit_page(&mut self, cx: &mut Context<Self>) {
        self.fit_width = false;
        self.set_zoom(1.0, cx);
    }

    /// Fit Width: re-enable width fitting; `set_viewport_width` recomputes the
    /// scale on the next render. Mirrors Swift `zoomToFitWidth`.
    pub fn set_fit_width(&mut self, cx: &mut Context<Self>) {
        self.fit_width = true;
        self.rebuild_frames();
        cx.notify();
    }

    pub fn zoom_in(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.fit_width = false;
        self.set_zoom((self.zoom + 0.25).min(ZOOM_MAX), cx);
    }

    pub fn zoom_out(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.fit_width = false;
        self.set_zoom((self.zoom - 0.25).max(ZOOM_MIN), cx);
    }

    fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        if (zoom - self.zoom).abs() < 1e-4 {
            return;
        }
        self.zoom = zoom;
        self.rebuild_frames();
        cx.notify();
    }

    /// Zoom around a document point so the content under the pinch center
    /// stays under the same screen position.
    fn zoom_at(
        &mut self,
        factor: f32,
        screen_point: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let bounds = self.scroll_handle.bounds();
        // Zoom in keeps the document point under the fingers fixed. Zoom out
        // anchors at the viewport centre so the shrinking page stays centred.
        let zoom_out = factor < 1.0;
        let anchor = if zoom_out {
            bounds.center()
        } else {
            screen_point
        };
        self.zoom_around(
            factor,
            anchor,
            cx,
            if zoom_out {
                "viewport-center"
            } else {
                "pinch-point"
            },
        );
    }

    /// macOS-style wheel zoom keeps the document point under the pointer fixed
    /// in both zoom directions.
    fn zoom_at_cursor(
        &mut self,
        factor: f32,
        screen_point: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.zoom_around(factor, screen_point, cx, "cursor");
    }

    fn zoom_around(
        &mut self,
        factor: f32,
        anchor: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
        anchor_label: &str,
    ) {
        let old_zoom = self.zoom;
        let new_zoom = (old_zoom * factor.clamp(0.8, 1.25)).clamp(ZOOM_MIN, ZOOM_MAX);
        if (new_zoom - old_zoom).abs() < 1e-4 {
            return;
        }
        let bounds = self.scroll_handle.bounds();
        let local = anchor - bounds.origin;
        let old_inset = self.horizontal_inset();
        let doc_x =
            (local.x.as_f32() - self.scroll_handle.offset().x.as_f32() - old_inset) / old_zoom;
        let doc_y = (local.y.as_f32() - self.scroll_handle.offset().y.as_f32()) / old_zoom;
        self.fit_width = false;
        self.set_zoom(new_zoom, cx);
        let new_inset = self.horizontal_inset();
        self.scroll_handle.set_offset(point(
            px(local.x.as_f32() - new_inset - doc_x * new_zoom),
            px(local.y.as_f32() - doc_y * new_zoom),
        ));
        log::debug!(
            "[Render] zoom factor: {} zoom: {} -> {} anchor: {} doc: ({:.1}, {:.1})",
            factor,
            old_zoom,
            new_zoom,
            anchor_label,
            doc_x,
            doc_y
        );
        // cx.notify() above schedules the next render, which recomputes the
        // viewport and dispatches the new tile generation.
    }

    fn rebuild_frames(&mut self) {
        self.frames = page_frame(&self.page_sizes);
        if self.fit_width {
            // `page_frame` reserves PAGE_MARGIN_PT on each side. Shift pages
            // right so Fit Width can reserve FIT_WIDTH_MARGIN_PT symmetrically.
            let shift = FIT_WIDTH_MARGIN_PT - PAGE_MARGIN_PT;
            for frame in &mut self.frames {
                frame.rect.origin.x += shift;
            }
        }
    }

    fn current_viewport(&self, window: &Window) -> Option<Viewport> {
        let bounds = self.scroll_handle.bounds();
        let width = bounds.size.width.as_f32();
        let raw_height = bounds.size.height.as_f32();
        // GPUI's ScrollHandle bounds can report the scrollable content height
        // during a wheel event. Without clamping, every page in the document
        // becomes "visible" and the serial PDFium queue is flooded.
        let window_height = window.viewport_size().height.as_f32();
        let height = if raw_height > window_height && window_height > 0.0 {
            log::debug!(
                "[Render][Scroll] viewport height clamped {} -> {}",
                raw_height,
                window_height
            );
            window_height
        } else {
            raw_height
        };
        if width <= 0.0 || height <= 0.0 {
            return None;
        }
        let offset = self.scroll_handle.offset();
        let inset = self.horizontal_inset();
        let viewport = Viewport::new(Rect::new(
            (-offset.x.as_f32() - inset) / self.zoom,
            -offset.y.as_f32() / self.zoom,
            width / self.zoom,
            height / self.zoom,
        ));
        Some(viewport)
    }

    fn local_viewport(&self, viewport: &Viewport, frame: &PageFrame) -> Viewport {
        Viewport::new(Rect::new(
            viewport.visible.origin.x - frame.rect.origin.x,
            viewport.visible.origin.y - frame.rect.origin.y,
            viewport.visible.size.width,
            viewport.visible.size.height,
        ))
    }

    fn horizontal_page_margin(&self) -> f32 {
        if self.fit_width {
            FIT_WIDTH_MARGIN_PT
        } else {
            PAGE_MARGIN_PT
        }
    }

    /// Extra left padding when the page stack is narrower than the viewport.
    /// GPUI cannot scroll a child smaller than its container, so the page must
    /// be drawn inside an enlarged content area to stay horizontally centred.
    fn horizontal_inset(&self) -> f32 {
        let content_pt = self
            .frames
            .iter()
            .map(|frame| frame.rect.origin.x + frame.rect.size.width)
            .fold(0.0f32, f32::max)
            + self.horizontal_page_margin();
        let content_px = content_pt * self.zoom;
        // Use the same width source as fit-width zoom. ScrollHandle::bounds()
        // lags one frame behind during the sidebar animation, which would make
        // the inset swell then collapse and shift the page horizontally.
        let viewport_px = self
            .layout_width
            .unwrap_or_else(|| self.scroll_handle.bounds().size.width.as_f32());
        if viewport_px > content_px {
            (viewport_px - content_px) * 0.5
        } else {
            0.0
        }
    }

    fn content_height(&self) -> f32 {
        self.frames
            .last()
            .map(|frame| frame.rect.origin.y + frame.rect.size.height)
            .unwrap_or(0.0)
            + BOTTOM_INSET_PT
    }

    /// Mark a wheel scroll as active and schedule the settle pass that will
    /// request high-resolution tiles once the wheel stops.
    fn begin_scroll(&mut self, cx: &mut Context<Self>) {
        self.scrolling = true;
        self.scroll_generation += 1;
        let generation = self.scroll_generation;
        log::debug!(
            "[Render][Scroll] begin gen={} offset={:?}",
            generation,
            self.scroll_handle.offset()
        );
        self.scroll_idle_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SCROLL_IDLE_DELAY).await;
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |view: &mut Self, cx| {
                    log::debug!(
                        "[Render][Scroll] idle tick gen={} current={} scrolling={}",
                        generation,
                        view.scroll_generation,
                        view.scrolling
                    );
                    if !view.scrolling || view.scroll_generation != generation {
                        return;
                    }
                    view.scrolling = false;
                    view.last_dispatch = None;
                    log::debug!(
                        "[Render][Scroll] settled gen={} offset={:?} -> requeue tiles",
                        generation,
                        view.scroll_handle.offset()
                    );
                    cx.notify();
                });
            }
        }));
    }

    pub fn update_viewport(
        &mut self,
        viewport: Viewport,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        log::debug!(
            "[Render][Scroll] update enter pages={} zoom={} scrolling={} last={:?} viewport={:?}",
            self.frames.len(),
            self.zoom,
            self.scrolling,
            self.last_dispatch,
            viewport
        );
        let tile_bucket = ScaleBucket::from_scale(self.zoom * window.scale_factor());
        if let Some(old) = self.last_tile_bucket.filter(|old| *old != tile_bucket) {
            log::debug!(
                "[Render][Zoom] bucket {} -> {} zoom={:.3} device={:.2}",
                old.0,
                tile_bucket.0,
                self.zoom,
                window.scale_factor()
            );
        }
        self.last_tile_bucket = Some(tile_bucket);

        let dispatch_key = (viewport, self.zoom);
        if self.last_dispatch == Some(dispatch_key) {
            log::debug!(
                "[Render][Scroll] update coalesced scrolling={}",
                self.scrolling
            );
            return;
        }
        self.last_dispatch = Some(dispatch_key);
        self.viewport = viewport;
        // Swift PDFView: the current page is the first one whose top edge has
        // passed the viewport midline.
        let midline = viewport.visible.origin.y + viewport.visible.size.height * 0.5;
        let current = self
            .frames
            .iter()
            .rev()
            .find(|frame| frame.rect.origin.y <= midline)
            .map(|frame| frame.index)
            .or_else(|| {
                arc_pdf_worker::strictly_visible_pages(&self.frames, &viewport)
                    .into_iter()
                    .next()
            })
            .unwrap_or(0);
        if current != self.current_page {
            self.current_page = current;
            cx.emit(VisiblePageChanged(current));
        }
        let wanted: Vec<usize> = visible_pages(&self.frames, &viewport);
        let wanted_set: HashSet<usize> = wanted.iter().copied().collect();
        self.load_links(cx);
        log::debug!(
            "[Render][Scroll] wanted pages={} current={} scrolling={} tile_requests={} pages={:?}",
            wanted.len(),
            current,
            self.scrolling,
            !self.scrolling,
            wanted
        );

        for index in wanted {
            let frame = self.frames[index];
            let entity = match self.pages.get(&index) {
                Some(entity) => entity.clone(),
                None => {
                    let entity = cx.new(|cx| PageView::new(index, frame.size_pt, cx));
                    self.pages.insert(index, entity.clone());
                    entity
                }
            };
            // pdfcraft-style: render the whole page at the exact device scale
            // so the steady-state image is 1 texel per screen pixel — no
            // resampling blur. Only pages too large for a single raster are
            // capped; those use tiles on top of this backdrop.
            let (scale, capped) =
                whole_page_scale(frame.size_pt, self.zoom, window.scale_factor());
            let key = PreviewKey::exact(
                self.document_id,
                PageId(index as u32),
                scale,
                RenderFlags::default(),
                self.content_generation,
            );
            mem_log(format!(
                "[scale] page={} zoom={:.3} device={:.2} scale={:.3} capped={} page_pt={:.0}x{:.0} raster_px={:.0}x{:.0} cache_entries={} cache_MB={:.1}",
                index,
                self.zoom,
                window.scale_factor(),
                scale,
                capped,
                frame.size_pt.width,
                frame.size_pt.height,
                scale * frame.size_pt.width,
                scale * frame.size_pt.height,
                self.preview_cache.len(),
                self.preview_cache.used_bytes() as f64 / 1_048_576.0,
            ));
            if let Some(bytes) = self.preview_cache.compressed(&key).map(|b| b.to_vec()) {
                let page_entity = entity.downgrade();
                let generation = key.generation;
                let decode_guard = RenderGuard::for_preview(
                    RenderKey::preview(
                        self.document_id,
                        PageId(index as u32),
                        key.bucket,
                        generation,
                        RenderFlags::default(),
                    ),
                    Priority::Prefetch,
                    RenderScope::Thumbnail,
                    true,
                );
                decode_guard.set_generation(generation);
                let can_decode = entity.update(cx, |page, _| {
                    page.begin_preview(decode_guard.clone(), generation, key.scale_bits)
                });
                if can_decode {
                    cx.spawn(async move |_, cx| {
                        let decoded = cx
                            .background_executor()
                            .spawn(async move { PreviewCache::decode(&bytes) })
                            .await;
                        let image = decoded.map(|decoded| {
                            crate::page_view::image_from_rgba(
                                decoded.width,
                                decoded.height,
                                decoded.pixels,
                            )
                        });
                        if let Some(page) = page_entity.upgrade() {
                            page.update(cx, |page, cx| {
                                page.finish_preview(image, generation, key.scale_bits);
                                cx.notify();
                            });
                        }
                    })
                    .detach();
                }
            }
            if !entity.read(cx).has_preview_at_scale(key.scale_bits) {
                let in_visible = viewport.visible.intersects(frame.rect);
                let role_key = RenderKey::preview(
                    self.document_id,
                    PageId(index as u32),
                    key.bucket,
                    key.generation,
                    RenderFlags::default(),
                );
                let guard = RenderGuard::for_preview(
                    role_key,
                    if in_visible {
                        Priority::Preview
                    } else {
                        Priority::Prefetch
                    },
                    if in_visible {
                        RenderScope::VisiblePreview
                    } else {
                        RenderScope::PrefetchPreview
                    },
                    true,
                );
                guard.set_generation(key.generation);
                guard.publish_viewport(&viewport, frame.rect, self.content_height());
                if entity.update(cx, |page, _| {
                    page.begin_preview(guard.clone(), key.generation, key.scale_bits)
                }) {
                    log::debug!("[Render] submit preview page: {} scale: {}", index, scale);
                    let actor = self.actor.clone();
                    let page_id = PageId(index as u32);
                    let reader = cx.entity().downgrade();
                    let page_entity = entity.downgrade();
                    cx.spawn(async move |_, cx| {
                        let result = actor.render_page(page_id, scale, guard.clone()).await;
                        let raster = match result {
                            Ok(Ok(raster)) if guard.can_render_in_region(key.generation) => {
                                Some(raster)
                            }
                            Ok(Err(error)) => {
                                log::warn!("preview failed page {}: {}", page_id.0 + 1, error);
                                None
                            }
                            _ => None,
                        };
                        log::debug!(
                            "[Render] preview result page: {} raster: {:?}",
                            page_id.0,
                            raster.as_ref().map(|r| (r.width, r.height))
                        );
                        mem_log(format!(
                            "[raster] page={} scale={:.3} size={:?} rgba_MB={:.1}",
                            key.page.0,
                            scale,
                            raster.as_ref().map(|r| (r.width, r.height)),
                            raster.as_ref().map(|r| r.pixels.len() as f64 / 1_048_576.0).unwrap_or(0.0),
                        ));
                        let image = raster.as_ref().map(crate::page_view::image_from_raster);
                        let compressed = cx
                            .background_executor()
                            .spawn(async move {
                                raster.and_then(|raster| {
                                    arc_pdf_render::encode_rgba(
                                        &raster.pixels,
                                        raster.width as u32,
                                        raster.height as u32,
                                    )
                                    .ok()
                                })
                            })
                            .await;
                        let valid = guard.can_render_in_region(key.generation);
                        let _ =
                            page_entity.update(cx, |page: &mut crate::page_view::PageView, cx| {
                                page.finish_preview(
                                    if valid { image } else { None },
                                    key.generation,
                                    key.scale_bits,
                                );
                                cx.notify();
                            });
                        if valid {
                            if let (Some(bytes), Some(reader)) = (compressed, reader.upgrade()) {
                                cx.update_entity(&reader, |view: &mut Self, cx| {
                                    let webp_mb = bytes.len() as f64 / 1_048_576.0;
                                    view.preview_cache.insert_compressed(key, bytes);
                                    mem_log(format!(
                                        "[cache+ ] page={} webp_MB={:.2} total_entries={} total_MB={:.1}",
                                        key.page.0,
                                        webp_mb,
                                        view.preview_cache.len(),
                                        view.preview_cache.used_bytes() as f64 / 1_048_576.0,
                                    ));
                                    cx.notify();
                                });
                            }
                        }
                    })
                    .detach();
                }
            }
            let local = self.local_viewport(&viewport, &frame);
            let zoom = self.zoom;
            let generation = self.content_generation;
            // pdfcraft: ordinary pages are served by one exact-scale whole-page
            // picture, capped to the GPU texture side. Detail tiles are held
            // while the view is travelling and requested when it settles.
            if !self.scrolling && capped {
                let actor = self.actor.clone();
                log::debug!(
                    "[Render] request tiles page: {} local: {:?} zoom: {} (capped)",
                    index,
                    local,
                    zoom
                );
                entity.update(cx, |page, page_cx| {
                    page.request_tiles(
                        local,
                        zoom,
                        generation,
                        self.document_id,
                        &actor,
                        window,
                        page_cx,
                    );
                });
            }
            if capped {
                let fallback = entity
                    .read(cx)
                    .fallback_bucket(&local, tile_bucket, generation);
                if let Some(bucket) = fallback {
                    log::debug!(
                        "[Render][Zoom] page={} current_bucket={} incomplete; painting cached bucket={}",
                        index,
                        tile_bucket.0,
                        bucket.0
                    );
                    self.fallback_buckets.insert(index, bucket);
                } else {
                    self.fallback_buckets.remove(&index);
                }
            } else {
                self.fallback_buckets.remove(&index);
            }
        }
        self.fallback_buckets
            .retain(|index, _| wanted_set.contains(index));
        log::debug!(
            "[Render][Scroll] preview/tile pass done pages={} scrolling={} offset={:?}",
            wanted_set.len(),
            self.scrolling,
            self.scroll_handle.offset()
        );

        for (index, entity) in &self.pages {
            let in_band = self
                .frames
                .get(*index)
                .is_some_and(|frame| viewport.prefetch().intersects(frame.rect));
            let local = self
                .frames
                .get(*index)
                .map(|frame| self.local_viewport(&viewport, frame));
            entity.update(cx, |page, _| {
                page.update_visibility(in_band, local);
                page.publish_viewport(in_band, local);
            });
        }

        if !self.scrolling {
            self.request_visible_annotation_layers(cx);
        }
        self.removal_task = Some(self.schedule_removal(wanted_set, cx));
        cx.notify();
    }

    fn schedule_removal(&mut self, wanted: HashSet<usize>, cx: &mut Context<Self>) -> Task<()> {
        let timer = cx.background_executor().timer(REMOVE_DELAY);
        let frames = self.frames.clone();
        let viewport = self.viewport;
        cx.spawn(async move |this, cx| {
            timer.await;
            if let Some(this) = this.upgrade() {
                let stale: Vec<(usize, Entity<PageView>)> =
                    cx.update_entity(&this, |view: &mut Self, _| {
                        let mut stale = Vec::new();
                        view.pages.retain(|index, entity| {
                            let in_band = frames
                                .get(*index)
                                .is_some_and(|frame| viewport.prefetch().intersects(frame.rect));
                            if !in_band {
                                stale.push((*index, entity.clone()));
                            }
                            in_band || wanted.contains(index)
                        });
                        stale
                    });
                let released: Vec<usize> = stale.iter().map(|(index, _)| *index).collect();
                for (_, entity) in stale {
                    entity.update(cx, |page, _| page.drop_guards());
                }
                if !released.is_empty() {
                    cx.update_entity(&this, |view, cx| {
                        cx.emit(PageResourcesReleased(released));
                        let _ = view;
                    });
                }
            }
        })
    }

    fn content_size(&self) -> gpui::Size<gpui::Pixels> {
        let width = self
            .frames
            .iter()
            .map(|frame| frame.rect.origin.x + frame.rect.size.width)
            .fold(0.0f32, f32::max)
            + self.horizontal_page_margin();
        let height = self
            .frames
            .iter()
            .map(|frame| frame.rect.origin.y + frame.rect.size.height)
            .fold(0.0f32, f32::max)
            + BOTTOM_INSET_PT;
        let viewport_width = self.scroll_handle.bounds().size.width.as_f32();
        let width_px = (width * self.zoom).max(viewport_width);
        gpui::Size::new(px(width_px), px(height * self.zoom))
    }

    fn paint_state(
        &self,
        cx: &App,
        bucket: ScaleBucket,
        generation: ContentGeneration,
    ) -> PaintState {
        let zoom = self.zoom;
        let inset = self.horizontal_inset();
        let all_page_bounds: Vec<Bounds<gpui::Pixels>> = self
            .frames
            .iter()
            .map(|frame| page_bounds(frame, zoom, inset))
            .collect();
        let mut previews = Vec::new();
        let mut tiles = Vec::new();
        let mut annotations = Vec::new();
        for (index, entity) in &self.pages {
            let page = entity.read(cx);
            if let Some(preview) = page.preview() {
                if let Some(frame) = self.frames.get(*index) {
                    log::debug!("[Render][Paint] preview page={} -> base layer", index);
                    previews.push((page_bounds(frame, zoom, inset), preview.0.clone()));
                }
            }
            // While a new bucket is incomplete, keep one complete older bucket
            // on screen instead of dropping to preview or mixing resolutions.
            let paint_bucket = self.fallback_buckets.get(index).copied().unwrap_or(bucket);
            let mut painted_tiles = 0usize;
            for (key, tile) in page.tiles() {
                if key.bucket != paint_bucket || key.generation != generation {
                    continue;
                }
                if let Some(frame) = self.frames.get(*index) {
                    tiles.push((tile_bounds(frame, tile, zoom, inset), tile.image.clone()));
                    painted_tiles += 1;
                }
            }
            log::debug!(
                "[Render][Paint] tiles page={} requested_bucket={} paint_bucket={} count={} fallback={}",
                index,
                bucket.0,
                paint_bucket.0,
                painted_tiles,
                paint_bucket != bucket
            );
        }
        log::debug!(
            "[Render][Paint] state previews={} tiles={} bucket={} generation={:?}",
            previews.len(),
            tiles.len(),
            bucket.0,
            generation
        );
        for key in select_annotation_layer_keys(&self.annotation_layers, bucket) {
            if let (Some(image), Some(frame), Some(rect)) = (
                self.annotation_layers.get(&key),
                self.frames.get(key.selection.page.0 as usize),
                self.annotation_rects.get(&key),
            ) {
                let bounds = Bounds::new(
                    point(
                        px((frame.rect.origin.x + rect.origin.x) * zoom + inset),
                        px((frame.rect.origin.y + rect.origin.y) * zoom),
                    ),
                    size(px(rect.size.width * zoom), px(rect.size.height * zoom)),
                );
                let multiply = self.multiply_annotations.contains(&key);
                annotations.push((bounds, image.clone(), multiply));
            }
        }
        // Keep canvas-local bounds here; the canvas closure adds its own
        // window origin before painting, exactly like previews and AP layers.
        let mut selections = Vec::new();
        if let Some(selection) = &self.selection.selection {
            if let Some(frame) = self.frames.get(selection.page.0 as usize) {
                for rect in &selection.rects {
                    selections.push(Bounds::new(
                        point(
                            px((frame.rect.origin.x + rect.origin.x) * zoom + inset),
                            px((frame.rect.origin.y + rect.origin.y) * zoom),
                        ),
                        size(px(rect.size.width * zoom), px(rect.size.height * zoom)),
                    ));
                }
            }
        }
        let mut annotation_outline = Vec::new();
        // macOS hides the selection chrome while an ink drag is active.
        let ink_dragging = self.ink_drag.is_some();
        if !ink_dragging {
            if let (Some(selection), Some(view_rect)) =
                (self.selected_annotation, self.selected_annotation_rect)
            {
                if let Some(frame) = self.frames.get(selection.page.0 as usize) {
                    let x = (frame.rect.origin.x + view_rect.origin.x) * zoom + inset;
                    let y = (frame.rect.origin.y + view_rect.origin.y) * zoom;
                    let w = view_rect.size.width * zoom;
                    let h = view_rect.size.height * zoom;
                    let (or, og, ob) = self
                        .annotation_snapshots
                        .iter()
                        .find(|snapshot| {
                            snapshot.page == selection.page && snapshot.index == selection.index
                        })
                        .map(|snapshot| snapshot.color)
                        .unwrap_or((0.0, 0.48, 1.0));
                    let mut builder = PathBuilder::stroke(px(1.5)).dash_array(&[px(4.), px(3.)]);
                    let start = point(px(x), px(y));
                    builder.move_to(start);
                    builder.line_to(point(px(x + w), px(y)));
                    builder.line_to(point(px(x + w), px(y + h)));
                    builder.line_to(point(px(x), px(y + h)));
                    builder.line_to(start);
                    if let Ok(path) = builder.build() {
                        annotation_outline.push(crate::annotation_layer::VectorPaintPath {
                            path,
                            color: gpui::Rgba {
                                r: or,
                                g: og,
                                b: ob,
                                a: 1.0,
                            },
                        });
                    }
                }
            }
        }

        let mut vectors = Vec::new();
        let mut vectors_multiply = Vec::new();
        let scroll_origin = self.scroll_handle.bounds().origin;
        // `build_vector_paths` adds this inset after scaling, so it must be
        // in pixels: horizontal page centring plus the scroll viewport's
        // window origin. Dividing by zoom shifted every ink/shape left.
        let vector_inset = inset + scroll_origin.x.as_f32();
        let vector_origin_y = scroll_origin.y.as_f32() / zoom;
        for key in select_annotation_layer_keys(&self.annotation_vector_layers, bucket) {
            if let (Some(snapshot), Some(frame)) = (
                self.annotation_vector_layers.get(&key),
                self.frames.get(key.selection.page.0 as usize),
            ) {
                // PDFium's `FPDFAnnot_GetColor` can return no colour for
                // imported ink appearances even when /C exists. The snapshot
                // loader reads /C from the dictionary, so use it as fallback;
                // otherwise `build_vector_paths` drops every ink stroke.
                let mut effective = snapshot.as_ref().clone();
                let snapshot_meta = self
                    .annotation_snapshots
                    .iter()
                    .find(|item| {
                        item.page == key.selection.page && item.index == key.selection.index
                    })
                    .map(|item| {
                        (
                            arc_pdf_engine::Rgb {
                                r: item.color.0,
                                g: item.color.1,
                                b: item.color.2,
                            },
                            item.alpha,
                        )
                    });
                let fallback = snapshot_meta.map(|(rgb, _)| rgb);
                let alpha = snapshot_meta.map_or(1.0, |(_, alpha)| alpha);
                match &mut effective.geometry {
                    arc_pdf_engine::VectorGeometry::Ink { stroke, .. } => {
                        if stroke.is_none() {
                            *stroke = fallback;
                        }
                    }
                    arc_pdf_engine::VectorGeometry::Paths { paths, .. } => {
                        for path in paths {
                            if path.has_stroke && path.stroke.is_none() {
                                path.stroke = fallback;
                            }
                        }
                    }
                    arc_pdf_engine::VectorGeometry::Empty => {}
                }
                let geometry = match &effective.geometry {
                    arc_pdf_engine::VectorGeometry::Ink {
                        strokes,
                        stroke,
                        line_width,
                    } => {
                        format!(
                            "ink strokes={} widths={:?} line={:.2} color={:?}",
                            strokes.len(),
                            strokes.iter().map(|s| s.len()).collect::<Vec<_>>(),
                            line_width,
                            stroke
                        )
                    }
                    arc_pdf_engine::VectorGeometry::Paths { paths, .. } => {
                        format!("paths={}", paths.len())
                    }
                    arc_pdf_engine::VectorGeometry::Empty => "empty".into(),
                };
                let built = crate::annotation_layer::build_vector_paths(
                    &effective,
                    frame.rect.origin.x,
                    frame.rect.origin.y + vector_origin_y,
                    frame.size_pt.height,
                    zoom,
                    vector_inset,
                );
                log::trace!(
                    "[Render][Annotation] vector build page={} index={} subtype={:?} {} -> paths={}",
                    key.selection.page.0,
                    key.selection.index,
                    snapshot.subtype,
                    geometry,
                    built.len()
                );
                let multiply =
                    snapshot.subtype == arc_pdf_engine::AnnotationSubtype::Ink && alpha < 0.999;
                if multiply {
                    vectors_multiply.extend(built);
                } else {
                    vectors.extend(built);
                }
            }
        }
        let mut draft = self.draft_paint_paths();
        if let Some(hover) = self.edit_hover_path() {
            draft.push(hover);
        }
        if let Some(selected) = self.edit_selection_path() {
            draft.push(selected);
        }
        if let Some(hover) = self.read_hover_path() {
            draft.push(hover);
        }
        draft.extend(self.text_edit_paint_paths());
        log::debug!(
            "[Render][Paint] state annotations={} vectors={} vectors_multiply={} draft={} outline={} scroll={:?}",
            annotations.len(),
            vectors.len(),
            vectors_multiply.len(),
            draft.len(),
            annotation_outline.len(),
            self.scroll_handle.bounds().origin
        );
        // Floating image during an Edit-mode drag: same canvas-space mapping
        // as annotation layers, painted above page content and below outlines.
        let image_drag_overlay = self.image_drag_overlay.as_ref().and_then(
            |(image, page, rect)| {
                let frame = self.frames.get(page.0 as usize)?;
                Some((
                    Bounds::new(
                        point(
                            px((frame.rect.origin.x + rect.origin.x) * zoom + inset),
                            px((frame.rect.origin.y + rect.origin.y) * zoom),
                        ),
                        size(px(rect.size.width * zoom), px(rect.size.height * zoom)),
                    ),
                    image.clone(),
                ))
            },
        );
        PaintState {
            page_bounds: all_page_bounds,
            previews,
            tiles,
            annotations,
            vectors,
            vectors_multiply,
            draft,
            annotation_outline,
            image_drag_overlay,
            selections,
            selection_tint: self.selection_tint.clone(),
            scroll_origin: self.scroll_handle.bounds().origin,
        }
    }

    fn render_inner(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        // Use the real window width here; ScrollHandle::bounds() is only set
        // after the first layout and reports a zero/placeholder width earlier.
        let window_width = window.viewport_size().width.as_f32();
        let window_height = window.viewport_size().height.as_f32();
        let fit_width_source = self.layout_width.unwrap_or(window_width);
        if fit_width_source > 0.0 {
            self.set_viewport_width(fit_width_source, cx);
        }
        // Apply a scheduled reading-position restore now that fit-width zoom
        // reflects the real layout width (macOS restoreInitialReadingPosition).
        if let Some((index, offset)) = self.pending_restore.take() {
            self.go_to_page_with_offset(index, offset, cx);
        }
        if let Some(viewport) = self.current_viewport(window) {
            self.update_viewport(viewport, window, cx);
        }

        let content_size = self.content_size();
        let current_bucket = ScaleBucket::from_scale(self.zoom * window.scale_factor());
        let state = self.paint_state(cx, current_bucket, self.content_generation);
        let custom_cursor = self.custom_cursor_style();
        let cursor = if self.pages_view_active {
            CursorStyle::Arrow
        } else if let Some(cursor) = custom_cursor {
            cursor
        } else {
            match self.tool_state.tool() {
                ToolKind::Read if self.ink_drag.is_some() => CursorStyle::ClosedHand,
                ToolKind::Read if self.tool_state.mode() == WorkMode::Edit => {
                    match self.edit_hover.as_ref().map(|hover| hover.kind) {
                        Some(edit::EditHoverKind::Text) => CursorStyle::IBeam,
                        Some(edit::EditHoverKind::Image | edit::EditHoverKind::Vector) => {
                            CursorStyle::OpenHand
                        }
                        Some(edit::EditHoverKind::Link) => CursorStyle::PointingHand,
                        None if self.hover_text => CursorStyle::IBeam,
                        None => CursorStyle::Arrow,
                    }
                }
                ToolKind::Read => {
                    // macOS `ReadToolController.cursorForElement`: links →
                    // pointingHand (no dashed outline), text → IBeam,
                    // note/ink/stamp → openHand, markup annotations → arrow.
                    if self.link_hover {
                        CursorStyle::PointingHand
                    } else if let Some(hover) = &self.read_hover {
                        read_hover::cursor_subtype(hover.subtype)
                    } else if self.hover_text {
                        CursorStyle::IBeam
                    } else {
                        CursorStyle::Arrow
                    }
                }
                ToolKind::TextSelect if self.hover_text => CursorStyle::IBeam,
                ToolKind::Hand => CursorStyle::OpenHand,
                ToolKind::InkPen
                | ToolKind::InkHighlighter
                | ToolKind::Rectangle
                | ToolKind::Circle
                | ToolKind::Line
                | ToolKind::Arrow
                | ToolKind::StickyNote
                | ToolKind::Stamp
                | ToolKind::Eraser => CursorStyle::Crosshair,
                _ => CursorStyle::Arrow,
            }
        };
        div()
            .id("pdf-view")
            .track_focus(&self.focus)
            .size_full()
            // `size_full()` resolves against a content-sized parent here and
            // lets the scroll container grow to the whole document. Pinning
            // the height keeps ScrollHandle.max_offset positive.
            .h(px(window_height))
            .cursor(cursor)
            // Enable both axes: zooming past the viewport width must allow
            // horizontal scrolling, not just vertical (macOS NSScrollView).
            .overflow_scroll()
            .track_scroll(&self.scroll_handle)
            .capture_scroll(cx.listener(|this: &mut Self, event: &ScrollEvent, window, cx| {
                // macOS-style wheel zoom keeps the document point under the
                // pointer fixed. Stop propagation so the scroll container does
                // not consume the same wheel delta.
                if !(event.modifiers.platform || event.modifiers.control) {
                    return;
                }
                let scroll_lines = match event.delta {
                    ScrollDelta::Lines(delta) => delta.y,
                    ScrollDelta::Pixels(delta) => {
                        delta.y.as_f32() / window.line_height().as_f32()
                    }
                };
                if scroll_lines.abs() < 1e-4 {
                    return;
                }
                this.zoom_at_cursor(
                    2.0_f32.powf(scroll_lines * WHEEL_ZOOM_STEP),
                    event.position,
                    cx,
                );
                this.refresh_selection_bounds(cx);
                cx.stop_propagation();
            }))
            .on_scroll(cx.listener(|this: &mut Self, event: &ScrollEvent, window, cx| {
                let before = this.scroll_handle.offset();
                log::debug!(
                    "[Render][Scroll] event delta={:?} mods={:?} offset_before={:?}",
                    event.delta,
                    event.modifiers,
                    before
                );
                this.begin_scroll(cx);
                if let Some(viewport) = this.current_viewport(window) {
                    this.update_viewport(viewport, window, cx);
                }
                cx.emit(PageIndicatorRequested(this.current_page));
                log::debug!(
                    "[Render][Scroll] event done offset_after={:?}",
                    this.scroll_handle.offset()
                );
                this.refresh_selection_bounds(cx);
            }))
            .capture_pinch(cx.listener(|this: &mut Self, event: &PinchEvent, window, cx| {
                log::debug!(
                    "[Render] pinch event delta: {} phase: {:?} position: {:?}",
                    event.delta, event.phase, event.position
                );
                window.prevent_default();
                this.zoom_at(2.0_f32.powf(event.delta * 2.0), event.position, cx);
                this.refresh_selection_bounds(cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this: &mut Self, event: &gpui::MouseDownEvent, window, cx| {
                    if this.pages_view_active {
                        return;
                    }
                    // Swift's FillSignSelectionTool reuses the same hit-test
                    // and ink-drag path as Read/Read; widget annotations are
                    // left to the Fill & Sign form-field path below.
                    let selection_tool = this.tool_state.tool() == ToolKind::Read;
                    if selection_tool
                        && (this.tool_state.mode() == WorkMode::Read
                            || this.tool_state.mode() == WorkMode::FillSign)
                    {
                        // Double-click belongs to text selection; only a
                        // single click activates the annotation panel / drag.
                        if event.click_count == 1 {
                            // Links take priority over annotations and text
                            // selection (Swift `elementAt` + handleLinkIfNeeded).
                            if this.tool_state.mode() == WorkMode::Read {
                                if let Some(point) = this.page_point_from_window(event.position) {
                                    let page_id = PageId(point.page as u32);
                                    if let Some(target) =
                                        this.link_at(page_id, Vec2::new(point.x, point.y))
                                    {
                                        cx.emit(LinkActivated { target });
                                        cx.stop_propagation();
                                        return;
                                    }
                                }
                            }
                            if let Some(hit) = this.hit_test_annotation(event.position).filter(|hit| {
                                !(this.tool_state.mode() == WorkMode::FillSign
                                    && hit.subtype == arc_pdf_engine::AnnotationSubtype::Widget)
                            }) {
                                log::info!(
                                    "[InkDrag] DOWN hit page={} index={} subtype={:?}",
                                    hit.page.0, hit.index, hit.subtype,
                                );
                                if hit.subtype == arc_pdf_engine::AnnotationSubtype::Ink {
                                    // macOS `InkAnnotationSession`: one click on
                                    // ink starts a move drag immediately.
                                    if let Some(point) = this.page_point_from_window(event.position) {
                                        this.select_annotation(
                                            hit.page.0 as usize, hit.index, false, cx,
                                        );
                                        this.begin_ink_drag(
                                            hit.page,
                                            hit.index,
                                            Vec2::new(point.x, point.y),
                                            hit.border_width,
                                            hit.color,
                                            cx,
                                        );
                                        cx.stop_propagation();
                                        return;
                                    }
                                }
                                this.select_annotation(
                                    hit.page.0 as usize,
                                    hit.index,
                                    false,
                                    cx,
                                );
                                this.emit_annotation_panel(Some(hit), cx);
                                cx.stop_propagation();
                                return;
                            }
                        }
                        this.clear_annotation_selection(cx);
                        this.emit_annotation_panel(None, cx);
                    }
                    if this.tool_state.mode() == WorkMode::FillSign {
                        let tool = this.tool_state.tool();
                        // Hand is Swift's HandTool: let the drawing path pan.
                        if tool != ToolKind::Hand {
                            if let Some(point) = this.page_point_from_window(event.position) {
                                if tool == ToolKind::FillSignature {
                                    this.fillsign_points = vec![Vec2::new(point.x, point.y)];
                                } else {
                                    this.fillsign_points.clear();
                                }
                                let points = this.fillsign_points.clone();
                                cx.emit(FillSignActionRequested {
                                    page: point.page,
                                    x: point.x,
                                    y: point.y,
                                    tool,
                                    phase: EditPhase::Down,
                                    points,
                                });
                            }
                            return;
                        }
                    }
                    let edit_tool = this.tool_state.tool();
                    if this.tool_state.mode() == WorkMode::Edit
                        && matches!(
                            edit_tool,
                            ToolKind::Read | ToolKind::Text | ToolKind::Image | ToolKind::Link
                        )
                    {
                        if let Some(point) = this.page_point_from_window(event.position) {
                            let page_id = PageId(point.page as u32);
                            let position = Vec2::new(point.x, point.y);
                            this.ensure_page_elements(page_id, cx);
                            let element = this.edit_element_at(page_id, position);
                            if let Some(selected) = element
                                .as_ref()
                                .filter(|element| matches!(element.kind, arc_pdf_engine::PageElementKind::Vector { .. }))
                            {
                                this.edit_selection = Some(edit::EditHover {
                                    page: selected.page,
                                    rect: selected.rect,
                                    kind: edit::EditHoverKind::Vector,
                                });
                            } else {
                                this.edit_selection = None;
                            }
                            if edit_tool != ToolKind::Read || element.is_some() {
                                cx.emit(EditActionRequested {
                                    page: point.page,
                                    x: point.x,
                                    y: point.y,
                                    tool: edit_tool,
                                    phase: EditPhase::Down,
                                    element,
                                });
                                return;
                            }
                            // Edit-mode blank click: notify the window so it
                            // can end the session and gray out the inspector,
                            // then keep the existing text-selection gesture.
                            cx.emit(EditActionRequested {
                                page: point.page,
                                x: point.x,
                                y: point.y,
                                tool: edit_tool,
                                phase: EditPhase::Down,
                                element: None,
                            });
                        } else if edit_tool != ToolKind::Read {
                            return;
                        }
                    }
                    if this.handle_drawing_mouse_down(event.position, window, cx) {
                        return;
                    }
                    this.handle_selection_mouse_down(event.position, event.click_count, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this: &mut Self, event: &MouseMoveEvent, window, cx| {
                if this.ink_drag.is_some() {
                    // Ink drag must be handled even when GPUI reports no pressed
                    // button on the move event (it still owns the gesture).
                    if let Some(point) = this.page_point_from_window(event.position) {
                        if let Some(drag) = this.ink_drag.as_mut() {
                            drag.current = Vec2::new(point.x, point.y);
                        }
                        // Translate the persistent vector layer in place, so
                        // the real annotation follows the pointer (no preview).
                        let dpdf = this.ink_drag.as_ref().map(|d| d.delta_pdf());
                        if let (Some(drag_clone), Some(dpdf)) =
                            (this.ink_drag.clone(), dpdf)
                        {
                            this.translate_ink_layer(&drag_clone, dpdf);
                        }
                        cx.notify();
                    } else {
                        log::info!("[InkDrag] MOVE off-page pos={:?}", event.position);
                    }
                    return;
                }
                if this.pages_view_active {
                    return;
                }
                if event.pressed_button != Some(MouseButton::Left) {
                    this.update_hover_cursor(event.position, cx);
                    this.update_edit_hover(event.position, cx);
                    return;
                }
                if this.tool_state.mode() == WorkMode::FillSign
                    && this.tool_state.tool() != ToolKind::Hand
                {
                    if let Some(point) = this.page_point_from_window(event.position) {
                        let tool = this.tool_state.tool();
                        if tool == ToolKind::FillSignature {
                            let next = Vec2::new(point.x, point.y);
                            let far = this
                                .fillsign_points
                                .last()
                                .map(|last| {
                                    (next.x - last.x).abs() > 1.5 || (next.y - last.y).abs() > 1.5
                                })
                                .unwrap_or(true);
                            if far {
                                this.fillsign_points.push(next);
                            }
                        }
                        let points = this.fillsign_points.clone();
                        cx.emit(FillSignActionRequested {
                            page: point.page,
                            x: point.x,
                            y: point.y,
                            tool,
                            phase: EditPhase::Move,
                            points,
                        });
                    }
                    return;
                }
                let edit_tool = this.tool_state.tool();
                if this.tool_state.mode() == WorkMode::Edit
                    && matches!(
                        edit_tool,
                        ToolKind::Read | ToolKind::Text | ToolKind::Image | ToolKind::Link
                    )
                {
                    if let Some(point) = this.page_point_from_window(event.position) {
                        cx.emit(EditActionRequested {
                            page: point.page,
                            x: point.x,
                            y: point.y,
                            tool: edit_tool,
                            phase: EditPhase::Move,
                            element: None,
                        });
                    }
                    return;
                }
                if this.handle_drawing_mouse_move(event.position, window, cx) {
                    return;
                }
                this.handle_selection_mouse_move(event.position, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this: &mut Self, _, _, cx| {
                    if this.pages_view_active {
                        return;
                    }
                    if this.tool_state.mode() == WorkMode::FillSign
                        && this.tool_state.tool() != ToolKind::Hand
                    {
                        let tool = this.tool_state.tool();
                        let points = std::mem::take(&mut this.fillsign_points);
                        cx.emit(FillSignActionRequested {
                            page: this.current_page(),
                            x: 0.0,
                            y: 0.0,
                            tool,
                            phase: EditPhase::Up,
                            points,
                        });
                        return;
                    }
                    let edit_tool = this.tool_state.tool();
                    if this.tool_state.mode() == WorkMode::Edit
                        && matches!(
                            edit_tool,
                            ToolKind::Read | ToolKind::Text | ToolKind::Image | ToolKind::Link
                        )
                    {
                        cx.emit(EditActionRequested {
                            page: this.current_page(),
                            x: 0.0,
                            y: 0.0,
                            tool: edit_tool,
                            phase: EditPhase::Up,
                            element: None,
                        });
                        return;
                    }
                    if this.ink_drag.is_some() {
                        log::info!("[InkDrag] UP -> finish_ink_drag drag={:?}", this.ink_drag.as_ref().map(|d| (d.page.0, d.index, d.delta())));
                        this.finish_ink_drag(cx);
                        return;
                    }
                    if this.handle_drawing_mouse_up(cx) {
                        return;
                    }
                    this.handle_selection_mouse_up(cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this: &mut Self, _, _, cx| {
                    if this.pages_view_active {
                        return;
                    }
                    if this.tool_state.mode() == WorkMode::FillSign
                        && this.tool_state.tool() == ToolKind::FillSignature
                        && !this.fillsign_points.is_empty()
                    {
                        // Swift commits the drawn signature on mouse-up; a
                        // release outside the page must not leak stale points.
                        let points = std::mem::take(&mut this.fillsign_points);
                        cx.emit(FillSignActionRequested {
                            page: this.current_page(),
                            x: 0.0,
                            y: 0.0,
                            tool: ToolKind::FillSignature,
                            phase: EditPhase::Up,
                            points,
                        });
                        return;
                    }
                    if this.ink_drag.is_some() {
                        this.finish_ink_drag(cx);
                        return;
                    }
                    if this.handle_drawing_mouse_up(cx) {
                        return;
                    }
                    this.handle_selection_mouse_up(cx);
                }),
            )
            .child(
                canvas(
                    move |_, _, _| (),
                    move |bounds, _, window, _| {
                        log::debug!(
                            "[Render][Paint] canvas begin previews={} tiles={} order=preview->tile",
                            state.previews.len(),
                            state.tiles.len()
                        );
                        // PageView background + drop shadow (Arc-macOS
                        // PageView.swift: white/black by render theme, shadow
                        // opacity 0.15, offset (0,-2), radius 4; no corner
                        // radius). Painted before page content so the PDF
                        // bitmap sits on top of the white/black background.
                        let page_dark = matches!(
                            window.appearance(),
                            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
                        );
                        let page_bg = if page_dark {
                            hsla(0., 0., 0., 1.)
                        } else {
                            hsla(0., 0., 1., 1.)
                        };
                        let page_shadow = BoxShadow {
                            color: hsla(0., 0., 0., 0.15),
                            offset: point(px(0.), px(-2.)),
                            blur_radius: px(4.),
                            spread_radius: px(0.),
                            inset: false,
                        };
                        for page in &state.page_bounds {
                            let target = *page + bounds.origin;
                            window.paint_drop_shadows(
                                target,
                                Corners::default(),
                                std::slice::from_ref(&page_shadow),
                            );
                            window.paint_quad(fill(target, page_bg));
                        }
                        // Paint the low-res full-page preview first, then the
                        // high-res tiles on top (Swift PageView layer order).
                        for (target, image) in &state.previews {
                            let target = *target + bounds.origin;
                            if target.intersects(&bounds) {
                                let _ = window.paint_image(
                                    target,
                                    target,
                                    Corners::default(),
                                    image.clone(),
                                    0,
                                    false,
                                );
                            }
                        }
                        log::debug!(
                            "[Render][Paint] preview layer done; overlaying {} tile images",
                            state.tiles.len()
                        );
                        for (target, image) in &state.tiles {
                            let target = *target + bounds.origin;
                            if target.intersects(&bounds) {
                                let _ = window.paint_image(
                                    target,
                                    target,
                                    Corners::default(),
                                    image.clone(),
                                    0,
                                    false,
                                );
                            }
                        }
                        // Text selection: Arc-macOS `TextHighlightsView` uses
                        // opaque #A8D2FD. The Swift view sits *below* the
                        // transparent PDF page layer; here the page is an
                        // opaque bitmap painted above, so the same colour is
                        // composited with Multiply to keep glyphs legible.
                        for rect in &state.selections {
                            let target = *rect + bounds.origin;
                            if !target.intersects(&bounds) {
                                continue;
                            }
                            window.with_blend_mode(BlendMode::Multiply, |window| {
                                let _ = window.paint_image(
                                    target,
                                    target,
                                    Corners::default(),
                                    state.selection_tint.clone(),
                                    0,
                                    false,
                                );
                            });
                        }
                        // Annotation AP layers sit above page content and
                        // below hover/session decorations (§5.7).
                        for (target, image, multiply) in &state.annotations {
                            let target = *target + bounds.origin;
                            if target.intersects(&bounds) {
                                if *multiply {
                                    // Blend against the framebuffer so the
                                    // annotation stays a separate, draggable
                                    // element while page text stays legible.
                                    window.with_blend_mode(BlendMode::Multiply, |window| {
                                        let _ = window.paint_image(
                                            target,
                                            target,
                                            Corners::default(),
                                            image.clone(),
                                            0,
                                            false,
                                        );
                                    });
                                } else {
                                    let _ = window.paint_image(
                                        target,
                                        target,
                                        Corners::default(),
                                        image.clone(),
                                        0,
                                        false,
                                    );
                                }
                            }
                        }
                        // Floating drag image (Swift ImageEditView rendering
                        // its extractedImage while detached). Painted above
                        // page content; the dashed outline is drawn after it.
                        if let Some((target, image)) = &state.image_drag_overlay {
                            let target = *target + bounds.origin;
                            let _ = window.paint_image(
                                target,
                                target,
                                Corners::default(),
                                image.clone(),
                                0,
                                false,
                            );
                        }
                        // Native vector annotations share the same layer slot.
                        // Geometry is rebuilt for the current zoom in paint_state
                        // and includes `scroll_origin`; translate by the delta
                        // to the canvas origin so it scrolls with page images.
                        let path_offset = point(
                            bounds.origin.x - state.scroll_origin.x,
                            bounds.origin.y - state.scroll_origin.y,
                        );
                        log::trace!(
                            "[Render][Paint] vector paths={} draft={} outline={} scroll={:?} canvas={:?} offset={:?}",
                            state.vectors.len(),
                            state.draft.len(),
                            state.annotation_outline.len(),
                            state.scroll_origin,
                            bounds.origin,
                            path_offset
                        );
                        for vector in &state.vectors {
                            window.paint_path(
                                vector.path.transformed(1.0, path_offset),
                                vector.color,
                            );
                        }
                        // Highlighter ink stays vector so the eraser can edit
                        // its strokes. GPUI's patched path blending lets the
                        // same path composite with Multiply.
                        window.with_blend_mode(BlendMode::Multiply, |window| {
                            for vector in &state.vectors_multiply {
                                window.paint_path(
                                    vector.path.transformed(1.0, path_offset),
                                    vector.color,
                                );
                            }
                        });
                        for vector in &state.draft {
                            window.paint_path(
                                vector.path.transformed(1.0, path_offset),
                                vector.color,
                            );
                        }
                        // Selection outline is built in canvas-local space,
                        // so it needs the full canvas origin, not just the
                        // scroll delta.
                        for outline in &state.annotation_outline {
                            window.paint_path(
                                outline.path.transformed(1.0, bounds.origin),
                                outline.color,
                            );
                        }
                    },
                )
                .w(content_size.width)
                .h(content_size.height),
            )
            .into_any_element()
    }
}

struct PaintState {
    /// Each page's frame, for the white/black page background and drop shadow.
    page_bounds: Vec<Bounds<gpui::Pixels>>,
    previews: Vec<(Bounds<gpui::Pixels>, std::sync::Arc<gpui::RenderImage>)>,
    tiles: Vec<(Bounds<gpui::Pixels>, std::sync::Arc<gpui::RenderImage>)>,
    annotations: Vec<(
        Bounds<gpui::Pixels>,
        std::sync::Arc<gpui::RenderImage>,
        bool,
    )>,
    vectors: Vec<crate::annotation_layer::VectorPaintPath>,
    vectors_multiply: Vec<crate::annotation_layer::VectorPaintPath>,
    draft: Vec<crate::annotation_layer::VectorPaintPath>,
    annotation_outline: Vec<crate::annotation_layer::VectorPaintPath>,
    /// Floating drag image in view pixels, painted above page content.
    image_drag_overlay: Option<(Bounds<gpui::Pixels>, Arc<gpui::RenderImage>)>,
    selections: Vec<Bounds<gpui::Pixels>>,
    selection_tint: Arc<gpui::RenderImage>,
    /// Origin captured from `ScrollHandle::bounds()`. Vector paths already
    /// include this origin, so paint translates them by the canvas delta.
    scroll_origin: gpui::Point<gpui::Pixels>,
}

/// Pick exactly one cached layer per annotation for the current zoom. Without
/// this, old scale buckets remain in the cache and are painted alongside the
/// new one; multiply layers stack and the highlight gets darker on every zoom.
fn select_annotation_layer_keys<V>(
    layers: &HashMap<crate::annotation_layer::AnnotationLayerKey, V>,
    target_bucket: arc_pdf_render::ScaleBucket,
) -> Vec<crate::annotation_layer::AnnotationLayerKey> {
    let distance =
        |bucket: arc_pdf_render::ScaleBucket| (bucket.0 as i32 - target_bucket.0 as i32).abs();
    let mut best: HashMap<
        crate::annotation_layer::AnnotationSelection,
        crate::annotation_layer::AnnotationLayerKey,
    > = HashMap::new();
    for &key in layers.keys() {
        match best.get_mut(&key.selection) {
            Some(current) => {
                let current_distance = distance(current.scale_bucket);
                let key_distance = distance(key.scale_bucket);
                // Ties prefer the higher bucket so the result is deterministic
                // and favours the sharper cached layer.
                if current_distance < key_distance
                    || (current_distance == key_distance
                        && current.scale_bucket.0 >= key.scale_bucket.0)
                {
                    continue;
                }
                *current = key;
            }
            None => {
                best.insert(key.selection, key);
            }
        }
    }
    best.into_values().collect()
}

/// PDF annotation rects use a bottom-left origin; the document view uses
/// top-left. Flip around the page height before any hit test or paint.
fn annotation_view_rect(rect: Rect, page_height: f32) -> Rect {
    Rect::new(
        rect.origin.x,
        page_height - rect.origin.y - rect.size.height,
        rect.size.width,
        rect.size.height,
    )
}

fn rect_contains_point(rect: Rect, x: f32, y: f32, tolerance: f32) -> bool {
    x >= rect.origin.x - tolerance
        && x <= rect.origin.x + rect.size.width + tolerance
        && y >= rect.origin.y - tolerance
        && y <= rect.origin.y + rect.size.height + tolerance
}

fn page_bounds(frame: &PageFrame, zoom: f32, inset: f32) -> Bounds<gpui::Pixels> {
    Bounds::new(
        point(
            px(frame.rect.origin.x * zoom + inset),
            px(frame.rect.origin.y * zoom),
        ),
        size(
            px(frame.rect.size.width * zoom),
            px(frame.rect.size.height * zoom),
        ),
    )
}

fn tile_bounds(
    frame: &PageFrame,
    tile: &crate::page_view::TileImage,
    zoom: f32,
    inset: f32,
) -> Bounds<gpui::Pixels> {
    let origin = point(
        px((frame.rect.origin.x + tile.rect.origin.x) * zoom + inset),
        px((frame.rect.origin.y + tile.rect.origin.y) * zoom),
    );
    // Adjacent tiles are snapped to device pixels independently, so their
    // shared edge can round to different positions. Overlap interior edges
    // only; page edges stay exact.
    let overlap_x = if tile.rect.origin.x + tile.rect.size.width < frame.rect.size.width {
        TILE_SEAM_OVERLAP_PX
    } else {
        0.0
    };
    let overlap_y = if tile.rect.origin.y + tile.rect.size.height < frame.rect.size.height {
        TILE_SEAM_OVERLAP_PX
    } else {
        0.0
    };
    Bounds::new(
        origin,
        size(
            px(tile.rect.size.width * zoom + overlap_x),
            px(tile.rect.size.height * zoom + overlap_y),
        ),
    )
}

impl gpui::EventEmitter<VisiblePageChanged> for PdfView {}
impl gpui::EventEmitter<LinkActivated> for PdfView {}
impl gpui::EventEmitter<PageIndicatorRequested> for PdfView {}
impl gpui::EventEmitter<PageResourcesReleased> for PdfView {}
impl gpui::EventEmitter<InkDragCommitted> for PdfView {}
impl gpui::EventEmitter<AnnotationSelected> for PdfView {}
impl gpui::EventEmitter<AnnotationSelectionCleared> for PdfView {}
impl gpui::EventEmitter<AnnotationPanelRequested> for PdfView {}
impl gpui::EventEmitter<SelectionChanged> for PdfView {}
impl gpui::EventEmitter<SelectionCommitted> for PdfView {}
impl gpui::EventEmitter<EditActionRequested> for PdfView {}
impl gpui::EventEmitter<FillSignActionRequested> for PdfView {}

impl Focusable for PdfView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PdfView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_inner(window, cx)
    }
}

fn color_bits(color: (f32, f32, f32)) -> u32 {
    let r = (color.0.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (color.1.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (color.2.clamp(0.0, 1.0) * 255.0).round() as u32;
    (r << 16) | (g << 8) | b
}

fn color_from_bits(bits: u32) -> (f32, f32, f32) {
    (
        ((bits >> 16) & 0xff) as f32 / 255.0,
        ((bits >> 8) & 0xff) as f32 / 255.0,
        (bits & 0xff) as f32 / 255.0,
    )
}

fn hex_color(color: (f32, f32, f32)) -> String {
    let bits = color_bits(color);
    format!(
        "#{:02x}{:02x}{:02x}",
        (bits >> 16) & 0xff,
        (bits >> 8) & 0xff,
        bits & 0xff
    )
}

fn cursor_spec(svg: &[u8], display_size: f32) -> Option<CustomCursorSpec> {
    let one_x = display_size.round().max(1.0) as u32;
    let two_x = (display_size * 2.0).round().max(2.0) as u32;
    Some(CustomCursorSpec {
        size: size(display_size, display_size),
        hotspot: point(display_size / 2.0, display_size / 2.0),
        images: vec![
            render_cursor_rgba(svg, one_x)?,
            render_cursor_rgba(svg, two_x)?,
        ],
        fallback: CursorStyle::Crosshair,
    })
}

fn render_cursor_rgba(svg: &[u8], pixel_size: u32) -> Option<CursorImage> {
    use resvg::tiny_skia::{Pixmap, Transform};
    use resvg::usvg;

    let options = usvg::Options::default();
    let tree = usvg::Tree::from_data(svg, &options).ok()?;
    let tree_size = tree.size();
    if tree_size.width() <= 0.0 || tree_size.height() <= 0.0 {
        return None;
    }
    let transform = Transform::from_scale(
        pixel_size as f32 / tree_size.width(),
        pixel_size as f32 / tree_size.height(),
    );
    let mut pixmap = Pixmap::new(pixel_size, pixel_size)?;
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    // tiny-skia stores premultiplied RGBA; GPui custom cursors take straight RGBA.
    let mut rgba = Vec::with_capacity((pixel_size * pixel_size * 4) as usize);
    for pixel in pixmap.data().as_chunks::<4>().0 {
        let alpha = pixel[3] as u32;
        if alpha == 0 {
            rgba.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            let straight = |value: &u8| ((*value as u32 * 255 + alpha / 2) / alpha).min(255) as u8;
            rgba.extend_from_slice(&[
                straight(&pixel[0]),
                straight(&pixel[1]),
                straight(&pixel[2]),
                pixel[3],
            ]);
        }
    }
    Some(CursorImage {
        width: pixel_size,
        height: pixel_size,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_cursor_svg_renders_straight_rgba() {
        let markup = render_cursor_rgba(HIGHLIGHT_CURSOR_SVG, 40).unwrap();
        assert_eq!(markup.width, 40);
        assert_eq!(markup.height, 40);
        assert_eq!(markup.rgba.len(), 40 * 40 * 4);
        assert!(markup.rgba.iter().any(|value| *value != 0));

        let brush = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"48\" height=\"48\" viewBox=\"0 0 24 24\">\
                     <circle cx=\"12\" cy=\"12\" r=\"10\" fill=\"rgba(255,214,0,0.5)\" stroke=\"white\" stroke-width=\"4\"/>\
                     </svg>";
        assert!(render_cursor_rgba(brush.as_bytes(), 48).is_some());
    }

    #[test]
    fn annotation_layer_selection_picks_one_closest_bucket() {
        let selection = crate::annotation_layer::AnnotationSelection {
            page: PageId(0),
            index: 0,
        };
        let mut layers = HashMap::new();
        layers.insert(
            crate::annotation_layer::AnnotationLayerKey::new(selection, ScaleBucket(0)),
            0,
        );
        layers.insert(
            crate::annotation_layer::AnnotationLayerKey::new(selection, ScaleBucket(4)),
            1,
        );
        layers.insert(
            crate::annotation_layer::AnnotationLayerKey::new(selection, ScaleBucket(8)),
            2,
        );

        let picked = select_annotation_layer_keys(&layers, ScaleBucket(6));
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].scale_bucket.0, 8);
    }

    #[test]
    fn annotation_rect_flips_from_pdf_to_view_coordinates() {
        // A rectangle near the top of a 792pt page: PDF bottom=700, height=30
        // maps to view top=62 (792 - 700 - 30).
        let view = annotation_view_rect(Rect::new(10.0, 700.0, 80.0, 30.0), 792.0);
        assert_eq!(view.origin.x, 10.0);
        assert_eq!(view.origin.y, 62.0);
        assert_eq!(view.size.width, 80.0);
        assert_eq!(view.size.height, 30.0);
    }

    #[test]
    fn annotation_hit_test_uses_view_rect_with_tolerance() {
        let view = Rect::new(10.0, 62.0, 80.0, 30.0);
        assert!(rect_contains_point(view, 20.0, 70.0, 3.0));
        assert!(rect_contains_point(view, 8.0, 70.0, 3.0));
        assert!(!rect_contains_point(view, 6.0, 70.0, 3.0));
        assert!(!rect_contains_point(view, 20.0, 96.0, 3.0));
    }
}
