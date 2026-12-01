//! `PdfView`: page geometry, scroll viewport, visible-page lifecycle and paint.
//!
//! Mirrors Swift `PDFView + DocumentView` responsibilities. Each page in the
//! prefetch band owns a `PageView` entity; the entity (and its tiles) dies
//! after 150ms outside the band.

use crate::page_view::PageView;
use crate::tool_state::{ToolKind, ToolState, WorkMode};
use arc_pdf_core::{ContentGeneration, PageId, Rect, Size as PdfSize};
use arc_pdf_render::{RenderFlags, ScaleBucket, Viewport};
use arc_pdf_viewer::{
    page_frame, preview_scale, strictly_visible_pages, visible_pages, BOTTOM_INSET_PT,
    PAGE_MARGIN_PT, EditCommand, PageFrame, PdfiumActor, PreviewCache, PreviewKey, RenderGuard,
};
use gpui::{
    canvas, div, point, px, size, App, AppContext, Bounds, ClickEvent, Context,
    Corners, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement, Render,
    ScrollEvent, ScrollHandle, StatefulInteractiveElement, Styled, Task, Window,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

const ZOOM_MIN: f32 = 0.25;
const ZOOM_MAX: f32 = 8.0;
const REMOVE_DELAY: Duration = Duration::from_millis(150);

/// Emitted when the strictly-visible page changes, used by the thumbnail panel.
pub struct VisiblePageChanged(pub usize);

/// Emitted when an annotation is selected from the navigation list or layer.
#[derive(Clone, Copy, Debug)]
pub struct AnnotationSelected(pub crate::annotation_layer::AnnotationSelection);

pub struct PdfView {
    actor: PdfiumActor,
    page_sizes: Vec<PdfSize>,
    frames: Vec<PageFrame>,
    pages: HashMap<usize, Entity<PageView>>,
    viewport: Viewport,
    zoom: f32,
    fit_width: bool,
    scroll_handle: ScrollHandle,
    focus: FocusHandle,
    removal_task: Option<Task<()>>,
    current_page: usize,
    content_generation: ContentGeneration,
    active_sessions: HashMap<usize, (u64, EditCommand)>,
    tool_state: ToolState,
    selected_annotation: Option<crate::annotation_layer::AnnotationSelection>,
    /// Document-scoped compressed preview cache, shared across all page views
    /// and their lifetimes. Keys encode scale/flags/generation (§5.3).
    preview_cache: PreviewCache,
    /// Rendered annotation layers keyed by stable identity + scale bucket.
    /// A missing key means no layer; an `Arc<RenderImage>` is a bitmap layer.
    annotation_layers: HashMap<crate::annotation_layer::AnnotationLayerKey, Arc<gpui::RenderImage>>,
    annotation_rects: HashMap<crate::annotation_layer::AnnotationLayerKey, arc_pdf_core::Rect>,
    pending_annotations: HashSet<crate::annotation_layer::AnnotationLayerKey>,
}

impl PdfView {
    pub fn new(actor: PdfiumActor, cx: &mut Context<Self>) -> Self {
        Self {
            actor,
            page_sizes: Vec::new(),
            frames: Vec::new(),
            pages: HashMap::new(),
            viewport: Viewport::new(Rect::new(0.0, 0.0, 0.0, 0.0)),
            zoom: 1.0,
            fit_width: true,
            scroll_handle: ScrollHandle::new(),
            focus: cx.focus_handle(),
            removal_task: None,
            current_page: 0,
            content_generation: ContentGeneration::default(),
            active_sessions: HashMap::new(),
            tool_state: ToolState::default(),
            selected_annotation: None,
            preview_cache: PreviewCache::new(),
            annotation_layers: HashMap::new(),
            annotation_rects: HashMap::new(),
            pending_annotations: HashSet::new(),
        }
    }

    /// Subscribe to visible page changes (called by PdfWindow after both entities exist).
    pub fn observe_navigation(
        &mut self,
        navigation: &Entity<crate::navigation::NavigationPanelController>,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe(navigation, |this, _, event, cx| {
            match event {
                crate::navigation::NavigationEvent::SelectPage(index) => this.go_to_page(*index, cx),
                crate::navigation::NavigationEvent::SelectPageWithOffset { page, y } => {
                    this.go_to_page_with_offset(*page, *y, cx);
                }
                crate::navigation::NavigationEvent::ToggleLayer { index, visible } => {
                    let actor = this.actor.clone();
                    let index = *index;
                    let visible = *visible;
                    cx.spawn(async move |_, _cx| {
                        actor.set_layer_visible(index, visible).await.ok();
                    })
                    .detach();
                }
                crate::navigation::NavigationEvent::SearchHighlight { page, rect } => {
                    this.go_to_search_hit(*page, *rect, cx);
                }
                crate::navigation::NavigationEvent::SelectAnnotation {
                    page,
                    index,
                    preserve_session,
                    subtype,
                    rect,
                } => {
                    this.select_annotation(*page, *index, *preserve_session, cx);
                    this.request_annotation_layer(
                        crate::annotation_layer::AnnotationLayerSnapshot {
                            selection: crate::annotation_layer::AnnotationSelection {
                                page: PageId(*page as u32),
                                index: *index,
                            },
                            subtype: *subtype,
                            rect: *rect,
                        },
                        cx,
                    );
                }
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
        self.selected_annotation = Some(crate::annotation_layer::AnnotationSelection {
            page: PageId(page as u32),
            index,
        });
        if !preserve_session {
            // Selecting an annotation clears draft/selection residue before
            // any new tool session is started.
            self.tool_state.end_session();
            self.active_sessions.clear();
        }
        cx.emit(AnnotationSelected(crate::annotation_layer::AnnotationSelection {
            page: PageId(page as u32),
            index,
        }));
        cx.notify();
    }

    /// Request the bitmap AP for a selected annotation. Layer creation is
    /// idempotent: the `(page, index, scale bucket)` key prevents duplicate
    /// layers on repeated selection. Vector representations are handled by
    /// the draft layer (not yet wired) and are intentionally not requested
    /// from the raster actor here.
    pub fn request_annotation_layer(
        &mut self,
        snapshot: crate::annotation_layer::AnnotationLayerSnapshot,
        cx: &mut Context<Self>,
    ) {
        use crate::annotation_layer::{AnnotationLayerKey, AnnotationRepresentation};
        if AnnotationRepresentation::for_subtype(snapshot.subtype, false)
            != AnnotationRepresentation::Bitmap
        {
            return;
        }
        let bucket = ScaleBucket::from_scale(self.zoom);
        let key = AnnotationLayerKey::new(snapshot.selection, bucket);
        if self.annotation_layers.contains_key(&key)
            || self.annotation_rects.contains_key(&key)
            || self.pending_annotations.contains(&key)
        {
            return;
        }
        self.pending_annotations.insert(key);
        let generation = self.content_generation;
        let guard = RenderGuard::with_generation(true, generation);
        let actor = self.actor.clone();
        let view = cx.entity().downgrade();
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
                Ok(Ok(Some(raster))) if guard.can_render(generation) => Some(raster),
                _ => None,
            };
            if let Some(view) = view.upgrade() {
                cx.update_entity(&view, |view: &mut Self, cx| {
                    view.pending_annotations.remove(&key);
                    if view.content_generation != generation {
                        return;
                    }
                    if let Some(raster) = raster {
                        view.annotation_layers
                            .insert(key, crate::page_view::image_from_raster(&raster));
                        view.annotation_rects.insert(key, snapshot.rect);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Scroll to the top of a page (Swift `PDFView.go(pageIndex:)`).
    pub fn go_to_page(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.frames.len() {
            return;
        }
        let top_pt = self.frames[index].rect.origin.y;
        self.scroll_handle
            .set_offset(point(px(0.), px(-top_pt * self.zoom)));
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
        cx.notify();
    }

    pub fn go_to_search_hit(
        &mut self,
        index: usize,
        rect: arc_pdf_core::Rect,
        cx: &mut Context<Self>,
    ) {
        if index >= self.frames.len() {
            return;
        }
        let frame = self.frames[index];
        let scroll_pt = frame.rect.origin.y + rect.origin.y;
        self.scroll_handle
            .set_offset(point(px(0.), px(-scroll_pt * self.zoom)));
        cx.notify();
    }

    pub fn page_count(&self) -> usize {
        self.frames.len()
    }

    pub fn page_size(&self, index: usize) -> Option<PdfSize> {
        self.frames.get(index).map(|frame| frame.size_pt)
    }

    pub fn current_page(&self) -> usize {
        self.current_page
    }

    pub fn set_document(&mut self, sizes: Vec<PdfSize>, cx: &mut Context<Self>) {
        self.page_sizes = sizes;
        self.rebuild_frames();
        cx.notify();
    }

    pub fn content_generation(&self) -> ContentGeneration {
        self.content_generation
    }

    /// Replace the content generation snapshot after a committed edit. Cached
    /// pixels from older generations are dropped before new requests enqueue.
    pub fn set_content_generation(&mut self, generation: ContentGeneration, cx: &mut Context<Self>) {
        if generation == self.content_generation {
            return;
        }
        self.content_generation = generation;
        self.preview_cache.retain_generation(generation);
        self.annotation_layers.clear();
        self.annotation_rects.clear();
        self.pending_annotations.clear();
        for page in self.pages.values() {
            page.update(cx, |page, _| page.invalidate_generation(generation));
        }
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

    /// Visible-page + active-session provider used by the save path. Pages
    /// are collected from the strict visible rect; empty sessions are omitted.
    pub fn commit_data(&self) -> Vec<(u64, EditCommand)> {
        let visible: std::collections::HashSet<usize> =
            strictly_visible_pages(&self.frames, &self.viewport)
                .into_iter()
                .collect();
        self.active_sessions
            .iter()
            .filter(|(page, (_, command))| visible.contains(page) && !command.is_empty())
            .map(|(_, (id, command))| (*id, command.clone()))
            .collect()
    }

    /// Drain visible active sessions for a commit-all pass.
    pub fn active_sessions_for_commit(&mut self) -> Vec<(u64, EditCommand)> {
        let visible: std::collections::HashSet<usize> =
            strictly_visible_pages(&self.frames, &self.viewport)
                .into_iter()
                .collect();
        let drained: Vec<(usize, (u64, EditCommand))> = self
            .active_sessions
            .iter()
            .filter(|(page, (_, command))| visible.contains(page) && !command.is_empty())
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

    /// Begin a tool session, replacing the previous one. The session id must
    /// come from `PdfiumActor::begin_session` before calling this.
    pub fn begin_tool_session(&mut self, page: usize, id: u64, command: EditCommand) {
        self.set_active_session(page, id, command.clone());
        self.tool_state
            .begin_session(PageId(page as u32), id, command);
    }

    /// Run the tool-switch transaction. Non-empty sessions are committed by
    /// the caller; empty ones only need cleanup.
    pub fn switch_tool(
        &mut self,
        mode: WorkMode,
        tool: ToolKind,
    ) -> (crate::tool_state::SwitchReceipt, Vec<(u64, EditCommand)>) {
        let (receipt, commit) = self.tool_state.switch_tool(mode, tool);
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

    /// Fit the widest page to the viewport width (Swift `updateFitWidthMagnification`).
    pub fn set_viewport_width(&mut self, width_pt: f32, cx: &mut Context<Self>) {
        if !self.fit_width || width_pt <= 0.0 || self.frames.is_empty() {
            return;
        }
        let content_width = self
            .frames
            .iter()
            .map(|frame| frame.rect.origin.x + frame.rect.size.width + PAGE_MARGIN_PT)
            .fold(0.0f32, f32::max);
        if content_width <= 0.0 {
            return;
        }
        let target = width_pt / content_width;
        if (target - self.zoom).abs() > 0.0001 {
            self.zoom = target.clamp(ZOOM_MIN, ZOOM_MAX);
            cx.notify();
        }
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

    fn rebuild_frames(&mut self) {
        self.frames = page_frame(&self.page_sizes);
    }

    fn current_viewport(&self) -> Option<Viewport> {
        let bounds = self.scroll_handle.bounds();
        let width = bounds.size.width.as_f32();
        let height = bounds.size.height.as_f32();
        if width <= 0.0 || height <= 0.0 {
            return None;
        }
        let offset = self.scroll_handle.offset();
        let viewport = Viewport::new(Rect::new(
            -offset.x.as_f32() / self.zoom,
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

    pub fn update_viewport(
        &mut self,
        viewport: Viewport,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
                arc_pdf_viewer::strictly_visible_pages(&self.frames, &viewport)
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
            let scale = preview_scale(frame.size_pt);
            let key = PreviewKey::new(
                PageId(index as u32),
                ScaleBucket::from_scale(scale),
                RenderFlags::default(),
                self.content_generation,
            );
            if let Some(bytes) = self.preview_cache.compressed(&key) {
                let decoded = crate::page_view::image_from_compressed(bytes);
                if let Some(image) = decoded {
                    entity.update(cx, |page, _| {
                        page.publish_cached_preview(image, key.generation);
                    });
                }
            }
            if !entity.read(cx).has_preview() {
                let guard = RenderGuard::with_generation(true, key.generation);
                if entity.update(cx, |page, _| {
                    page.begin_preview(guard.clone(), key.generation)
                }) {
                    let actor = self.actor.clone();
                    let page_id = PageId(index as u32);
                    let reader = cx.entity().downgrade();
                    let page_entity = entity.downgrade();
                    cx.spawn(async move |_, cx| {
                        let result = actor.render_page(page_id, scale, guard.clone()).await;
                        let raster = match result {
                            Ok(Ok(raster)) if guard.can_render(key.generation) => Some(raster),
                            Ok(Err(error)) => {
                                arc_pdf_log::warn!(
                                    "preview failed page {}: {}",
                                    page_id.0 + 1,
                                    error
                                );
                                None
                            }
                            _ => None,
                        };
                        let compressed = raster.as_ref().and_then(|raster| {
                            arc_pdf_render::encode_rgba(
                                &raster.pixels,
                                raster.width as u32,
                                raster.height as u32,
                            )
                            .ok()
                        });
                        let image = raster
                            .as_ref()
                            .map(crate::page_view::image_from_raster);
                        let valid = guard.can_render(key.generation);
                        let _ = page_entity.update(cx, |page: &mut crate::page_view::PageView, _| {
                            page.finish_preview(if valid { image } else { None }, key.generation);
                        });
                        if valid {
                            if let (Some(bytes), Some(reader)) = (compressed, reader.upgrade()) {
                                cx.update_entity(&reader, |view: &mut Self, _| {
                                    view.preview_cache.insert_compressed(key, bytes);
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
            let actor = self.actor.clone();
            cx.with_window(cx.entity_id(), |window, app| {
                entity.update(app, |page, page_cx| {
                    page.request_tiles(local, zoom, generation, &actor, window, page_cx);
                });
            });
        }

        for (index, entity) in &self.pages {
            let in_band = self
                .frames
                .get(*index)
                .is_some_and(|frame| viewport.prefetch().intersects(frame.rect));
            let local = self
                .frames
                .get(*index)
                .map(|frame| self.local_viewport(&viewport, frame));
            entity.update(cx, |page, _| page.update_visibility(in_band, local));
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
                let stale: Vec<Entity<PageView>> = cx.update_entity(&this, |view: &mut Self, _| {
                    let mut stale = Vec::new();
                    view.pages.retain(|index, entity| {
                        let in_band = frames
                            .get(*index)
                            .is_some_and(|frame| viewport.prefetch().intersects(frame.rect));
                        if !in_band {
                            stale.push(entity.clone());
                        }
                        in_band || wanted.contains(index)
                    });
                    stale
                });
                for entity in stale {
                    entity.update(cx, |page, _| page.drop_guards());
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
            + PAGE_MARGIN_PT;
        let height = self
            .frames
            .iter()
            .map(|frame| frame.rect.origin.y + frame.rect.size.height)
            .fold(0.0f32, f32::max)
            + BOTTOM_INSET_PT;
        gpui::Size::new(px(width * self.zoom), px(height * self.zoom))
    }

    fn paint_state(&self, cx: &App) -> PaintState {
        let zoom = self.zoom;
        let mut previews = Vec::new();
        let mut tiles = Vec::new();
        let mut annotations = Vec::new();
        for (index, entity) in &self.pages {
            let page = entity.read(cx);
            if let Some(preview) = page.preview() {
                if let Some(frame) = self.frames.get(*index) {
                    previews.push((page_bounds(frame, zoom), preview.0.clone()));
                }
            }
            for (_, tile) in page.tiles() {
                if let Some(frame) = self.frames.get(*index) {
                    tiles.push((tile_bounds(frame, tile, zoom), tile.image.clone()));
                }
            }
        }
        for (key, image) in &self.annotation_layers {
            if let (Some(frame), Some(rect)) = (
                self.frames.get(key.selection.page.0 as usize),
                self.annotation_rects.get(key),
            ) {
                let bounds = Bounds::new(
                    point(
                        px((frame.rect.origin.x + rect.origin.x) * zoom),
                        px((frame.rect.origin.y + rect.origin.y) * zoom),
                    ),
                    size(px(rect.size.width * zoom), px(rect.size.height * zoom)),
                );
                annotations.push((bounds, image.clone()));
            }
        }
        PaintState { previews, tiles, annotations }
    }

    fn render_inner(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        // Use the real window width here; ScrollHandle::bounds() is only set
        // after the first layout and reports a zero/placeholder width earlier.
        let window_width = window.viewport_size().width.as_f32();
        if window_width > 0.0 {
            self.set_viewport_width(window_width, cx);
        }
        if let Some(viewport) = self.current_viewport() {
            self.update_viewport(viewport, window, cx);
        }
        let content_size = self.content_size();
        let state = self.paint_state(cx);
        div()
            .id("pdf-view")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll_handle)
            .on_scroll(cx.listener(|this: &mut Self, _: &ScrollEvent, window, cx| {
                if let Some(viewport) = this.current_viewport() {
                    this.update_viewport(viewport, window, cx);
                }
            }))
            .child(
                canvas(
                    move |_, _, _| (),
                    move |bounds, _, window, _| {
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
                        // Annotation AP layers sit above page content and
                        // below hover/session decorations (§5.7).
                        for (target, image) in &state.annotations {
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
                    },
                )
                .w(content_size.width)
                .h(content_size.height),
            )
            .into_any_element()
    }
}

struct PaintState {
    previews: Vec<(Bounds<gpui::Pixels>, std::sync::Arc<gpui::RenderImage>)>,
    tiles: Vec<(Bounds<gpui::Pixels>, std::sync::Arc<gpui::RenderImage>)>,
    annotations: Vec<(Bounds<gpui::Pixels>, std::sync::Arc<gpui::RenderImage>)>,
}

fn page_bounds(frame: &PageFrame, zoom: f32) -> Bounds<gpui::Pixels> {
    Bounds::new(
        point(px(frame.rect.origin.x * zoom), px(frame.rect.origin.y * zoom)),
        size(
            px(frame.rect.size.width * zoom),
            px(frame.rect.size.height * zoom),
        ),
    )
}

fn tile_bounds(frame: &PageFrame, tile: &crate::page_view::TileImage, zoom: f32) -> Bounds<gpui::Pixels> {
    let origin = point(
        px((frame.rect.origin.x + tile.rect.origin.x) * zoom),
        px((frame.rect.origin.y + tile.rect.origin.y) * zoom),
    );
    Bounds::new(
        origin,
        size(
            px(tile.rect.size.width * zoom),
            px(tile.rect.size.height * zoom),
        ),
    )
}

impl gpui::EventEmitter<VisiblePageChanged> for PdfView {}
impl gpui::EventEmitter<AnnotationSelected> for PdfView {}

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
