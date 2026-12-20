//! Left navigation panel with the Swift tab order.
//!
//! Reading-first migration: Thumbnail, Outline, Bookmark, Layers, Annotations
//! and Search are backed by send-safe snapshots from the PDFium actor.

use super::annotations::{AnnotationKey, AnnotationPreview};
use arc_pdf_canvas::tooltip::TipExt;
use arc_pdf_canvas::{
    AnnotationEdited, AnnotationSelected, AnnotationSelectionCleared, NavigationEvent,
    VisiblePageChanged,
};
use arc_pdf_worker::PdfiumActor;
use gpui::{
    canvas, div, px, svg, AnyElement, App, AppContext, Bounds, Context, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, RenderImage, ScrollHandle, StatefulInteractiveElement, Styled,
    Subscription, UTF16Selection, Window,
};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

const NAV_THUMBNAIL_SVG: &[u8] = include_bytes!("../../../assets/svg/nav_thumbnail.svg");
const NAV_OUTLINE_SVG: &[u8] = include_bytes!("../../../assets/svg/nav_outline.svg");
const NAV_BOOKMARK_SVG: &[u8] = include_bytes!("../../../assets/svg/nav_bookmark.svg");
const NAV_LAYERS_SVG: &[u8] = include_bytes!("../../../assets/svg/nav_layers.svg");
const NAV_ANNOTATIONS_SVG: &[u8] = include_bytes!("../../../assets/svg/nav_annotations.svg");
const NAV_SEARCH_SVG: &[u8] = include_bytes!("../../../assets/svg/nav_search.svg");

/// Segmented tab geometry: the selection pill is inset from the container so
/// it reads as a distinct tab rather than bleeding into the track edges.
const NAV_TAB_CONTAINER_H: f32 = 38.0;
const NAV_TAB_INSET_X: f32 = 4.0;
const NAV_TAB_INSET_Y: f32 = 3.0;

/// Theme tokens mirrored from Arc-macOS FPDFLightTheme / FPDFDarkTheme.
pub(crate) struct NavColors {
    pub(crate) dark: bool,
    pub(crate) segmented_bg: gpui::Hsla,
    pub(crate) indicator: gpui::Hsla,
    pub(crate) border: gpui::Hsla,
    pub(crate) text: gpui::Hsla,
    pub(crate) muted: gpui::Hsla,
    pub(crate) accent: gpui::Hsla,
    pub(crate) hover: gpui::Hsla,
    pub(crate) surface: gpui::Hsla,
    /// Annotation list tokens, copied from Arc-macOS FPDF(Dark|Light)Theme.
    pub(crate) annot_hover: gpui::Hsla,
    pub(crate) annot_selected_fill: gpui::Hsla,
    pub(crate) annot_selected_border: gpui::Hsla,
}

impl NavColors {
    pub(crate) fn new(dark: bool) -> Self {
        let rgb = |v: u32| -> gpui::Hsla { gpui::rgb(v).into() };
        if dark {
            Self {
                dark,
                segmented_bg: rgb(0x323232),
                indicator: gpui::hsla(0., 0., 1., 0.15),
                border: rgb(0x434343),
                text: rgb(0xE7E7E7),
                muted: rgb(0x98989D),
                accent: rgb(0x0A84FF),
                hover: gpui::hsla(0.60, 0.95, 0.55, 0.18),
                surface: rgb(0x2E2E2E),
                annot_hover: rgb(0x544B31),
                annot_selected_fill: rgb(0x544B31),
                annot_selected_border: rgb(0xCC9700),
            }
        } else {
            Self {
                dark,
                segmented_bg: rgb(0xEFEFEF),
                indicator: rgb(0xFFFFFF),
                border: rgb(0xC9CDD4),
                text: rgb(0x1D1D1F),
                muted: rgb(0x6E6E73),
                accent: rgb(0x007AFF),
                hover: gpui::hsla(0.60, 0.95, 0.50, 0.18),
                surface: rgb(0xFFFFFF),
                annot_hover: rgb(0xFFF7CD),
                annot_selected_fill: rgb(0xFFF7CD),
                annot_selected_border: rgb(0xFFE169),
            }
        }
    }
}

/// All panels in Swift `PDFNavigationType` order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavigationPanel {
    Thumbnail,
    Outline,
    Bookmark,
    Layers,
    Annotations,
    Search,
}

impl NavigationPanel {
    const ALL: [Self; 6] = [
        Self::Thumbnail,
        Self::Outline,
        Self::Bookmark,
        Self::Layers,
        Self::Annotations,
        Self::Search,
    ];

    fn icon(self) -> &'static [u8] {
        match self {
            Self::Thumbnail => NAV_THUMBNAIL_SVG,
            Self::Outline => NAV_OUTLINE_SVG,
            Self::Bookmark => NAV_BOOKMARK_SVG,
            Self::Layers => NAV_LAYERS_SVG,
            Self::Annotations => NAV_ANNOTATIONS_SVG,
            Self::Search => NAV_SEARCH_SVG,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Thumbnail => "Thumbnail",
            Self::Outline => "Outline",
            Self::Bookmark => "Bookmark",
            Self::Layers => "Layers",
            Self::Annotations => "Annotations",
            Self::Search => "Search",
        }
    }
}

/// Notifies the parent window when the sidebar tab changes, so overlays that
/// depend on the selected tab can re-render even though the child entity owns
/// the selection.
pub struct NavigationPanelChanged(pub NavigationPanel);

const TAB_ANIM_DURATION: Duration = Duration::from_millis(180);

/// Sliding indicator between the six navigation tabs.
#[derive(Clone, Copy)]
struct TabIndicatorAnimation {
    from: usize,
    to: usize,
    started: Instant,
}

pub struct NavigationPanelState {
    pub(crate) selected: NavigationPanel,
    tab_anim: Option<TabIndicatorAnimation>,
    pub(crate) page_count: usize,
    pub(crate) current_page: usize,
    pub(crate) actor: PdfiumActor,
    pub(crate) thumbnails: Vec<super::thumbnail::Thumbnail>,
    pub(crate) scroll_handle: ScrollHandle,
    /// One-shot request: scroll the thumbnail list to the selection only when
    /// the current page actually changes, never on ordinary scroll renders.
    pub(crate) pending_thumbnail_scroll: bool,
    pub(crate) annotation_scroll_handle: ScrollHandle,
    pub(crate) focus: FocusHandle,
    pub(crate) page_subscription: Option<Subscription>,
    annotation_subscriptions: Vec<Subscription>,
    pub(crate) pdf_view: Option<Entity<arc_pdf_canvas::PdfView>>,
    pub(crate) sidebar_width: Pixels,
    pub(crate) outline: super::outline::OutlinePanel,
    pub(crate) user_bookmarks: Vec<arc_pdfium::UserBookmark>,
    pub(crate) bookmarks_loaded: bool,
    pub(crate) layers: Vec<arc_pdf_worker::LayerSnapshot>,
    pub(crate) layers_loaded: bool,
    pub(crate) annotations: Vec<arc_pdfium::AnnotationSnapshot>,
    pub(crate) annotations_loaded: bool,
    pub(crate) annotation_expanded: HashSet<usize>,
    pub(crate) selected_annotation: Option<AnnotationKey>,
    /// One-shot request: scroll the annotation list to the selection only when
    /// selection actually changes, never on ordinary scroll-triggered renders.
    pub(crate) pending_annotation_scroll: bool,
    pub(crate) annotation_previews: HashMap<AnnotationKey, AnnotationPreview>,
    pub(crate) annotation_preview_inflight: HashSet<AnnotationKey>,
    pub(crate) annotation_export_open: bool,
    pub(crate) outline_query: String,
    pub(crate) bookmark_query: String,
    pub(crate) annotation_query: String,
    pub(crate) search_query: String,
    pub(crate) search_hits: Vec<arc_pdf_search::TextSearchHit>,
    pub(crate) search_loaded: bool,
    pub(crate) outline_loaded: bool,
    /// Focus target of the navigation search field (all four sidebar tabs).
    pub(crate) search_focus: FocusHandle,
    /// Caret position in the active field, in UTF-16 units (native IME space).
    search_caret_utf16: usize,
    /// Whether the caret is currently painted; toggled by the blink timer.
    search_caret_visible: bool,
    /// Cancels the previous blink loop when the field is refocused or edited.
    search_caret_blink_token: u64,
    /// Composing text from the IME; not committed to the query until accepted.
    search_marked: Option<String>,
    /// Paint-time field bounds + real text layout, shared with the canvas
    /// paint closure for pointer hit-testing (gpui-kit `last_bounds`/`last_layout`).
    search_capture: arc_pdf_canvas::SearchCapture,
    /// Incremented per query change so stale debounced searches are discarded.
    pub(crate) search_generation: u64,
}

impl NavigationPanelState {
    /// Panel currently shown in the sidebar; the bookmark corner is always
    /// visible while this is `Bookmark`.
    pub fn selected_panel(&self) -> NavigationPanel {
        self.selected
    }

    /// Whether a user bookmark targets `page` in the cached bookmark list.
    pub fn is_page_bookmarked(&self, page: usize) -> bool {
        self.user_bookmarks
            .iter()
            .any(|bookmark| bookmark.page.is_some_and(|id| id.0 as usize == page))
    }

    pub fn new(actor: PdfiumActor, cx: &mut Context<Self>) -> Self {
        Self {
            selected: NavigationPanel::Thumbnail,
            tab_anim: None,
            page_count: 0,
            current_page: 0,
            actor,
            thumbnails: Vec::new(),
            scroll_handle: ScrollHandle::new(),
            pending_thumbnail_scroll: false,
            annotation_scroll_handle: ScrollHandle::new(),
            focus: cx.focus_handle(),
            page_subscription: None,
            annotation_subscriptions: Vec::new(),
            pdf_view: None,
            sidebar_width: px(250.),
            outline: super::outline::OutlinePanel::new(),
            user_bookmarks: Vec::new(),
            bookmarks_loaded: false,
            layers: Vec::new(),
            layers_loaded: false,
            annotations: Vec::new(),
            annotations_loaded: false,
            annotation_expanded: HashSet::new(),
            selected_annotation: None,
            pending_annotation_scroll: false,
            annotation_previews: HashMap::new(),
            annotation_preview_inflight: HashSet::new(),
            annotation_export_open: false,
            outline_query: String::new(),
            bookmark_query: String::new(),
            annotation_query: String::new(),
            search_query: String::new(),
            search_hits: Vec::new(),
            search_loaded: false,
            outline_loaded: false,
            search_focus: cx.focus_handle(),
            search_caret_utf16: 0,
            search_caret_visible: true,
            search_caret_blink_token: 0,
            search_marked: None,
            search_capture: arc_pdf_canvas::new_search_capture(),
            search_generation: 0,
        }
    }

    /// Restart the 500ms caret blink loop (mirrors the PDF text editor).
    /// Each call bumps the token so any previous loop stops flipping state.
    fn start_search_caret_blink(&mut self, cx: &mut Context<Self>) {
        let token = self.search_caret_blink_token.wrapping_add(1);
        self.search_caret_blink_token = token;
        self.search_caret_visible = true;
        cx.notify();
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let Some(this) = this.upgrade() else { break };
            cx.update_entity(&this, |view: &mut Self, cx| {
                if view.search_caret_blink_token != token {
                    return;
                }
                view.search_caret_visible = !view.search_caret_visible;
                cx.notify();
            });
        })
        .detach();
    }

    /// Stop the blink loop and hide the caret when the field loses focus.
    fn stop_search_caret_blink(&mut self) {
        self.search_caret_blink_token = self.search_caret_blink_token.wrapping_add(1);
        self.search_caret_visible = false;
    }

    /// Query bound to the sidebar search field currently on screen.
    fn active_search_query(&self) -> Option<&str> {
        match self.selected {
            NavigationPanel::Outline => Some(&self.outline_query),
            NavigationPanel::Bookmark => Some(&self.bookmark_query),
            NavigationPanel::Annotations => Some(&self.annotation_query),
            NavigationPanel::Search => Some(&self.search_query),
            NavigationPanel::Thumbnail | NavigationPanel::Layers => None,
        }
    }

    fn active_search_query_mut(&mut self) -> Option<&mut String> {
        match self.selected {
            NavigationPanel::Outline => Some(&mut self.outline_query),
            NavigationPanel::Bookmark => Some(&mut self.bookmark_query),
            NavigationPanel::Annotations => Some(&mut self.annotation_query),
            NavigationPanel::Search => Some(&mut self.search_query),
            NavigationPanel::Thumbnail | NavigationPanel::Layers => None,
        }
    }

    /// Replace a UTF-16 range in the active query; returns the new caret.
    fn replace_active_search_range(&mut self, range: Range<usize>, text: &str) -> usize {
        let Some(query) = self.active_search_query_mut() else {
            return 0;
        };
        let mut units: Vec<u16> = query.encode_utf16().collect();
        let start = range.start.min(units.len());
        let end = range.end.min(units.len()).max(start);
        let insert: Vec<u16> = text.encode_utf16().collect();
        units.splice(start..end, insert.iter().copied());
        let caret = start + insert.len();
        *query = String::from_utf16_lossy(&units);
        caret
    }

    /// Move the caret by one code point, never splitting a surrogate pair.
    fn move_search_caret(&mut self, delta: i32) {
        let Some(query) = self.active_search_query() else {
            return;
        };
        let units: Vec<u16> = query.encode_utf16().collect();
        let len = units.len() as i32;
        let mut at = self.search_caret_utf16.min(units.len()) as i32;
        if delta < 0 {
            at = (at - 1).max(0);
            while at > 0 && (0xDC00..=0xDFFF).contains(&units[at as usize]) {
                at -= 1;
            }
        } else {
            at = (at + 1).min(len);
            while at < len && (0xDC00..=0xDFFF).contains(&units[at as usize]) {
                at += 1;
            }
        }
        self.search_caret_utf16 = at as usize;
    }

    /// Backspace/Delete one code point. Returns whether the query changed.
    fn delete_search_codepoint(&mut self, backwards: bool) -> bool {
        let Some(query) = self.active_search_query() else {
            return false;
        };
        let units: Vec<u16> = query.encode_utf16().collect();
        let caret = self.search_caret_utf16.min(units.len());
        let (start, end) = if backwards {
            if caret == 0 {
                return false;
            }
            let mut start = caret - 1;
            while start > 0 && (0xDC00..=0xDFFF).contains(&units[start]) {
                start -= 1;
            }
            (start, caret)
        } else {
            if caret == units.len() {
                return false;
            }
            let mut end = caret + 1;
            while end < units.len() && (0xDC00..=0xDFFF).contains(&units[end]) {
                end += 1;
            }
            (caret, end)
        };
        self.search_caret_utf16 = self.replace_active_search_range(start..end, "");
        true
    }

    fn clear_search_query(&mut self) -> bool {
        let changed = self
            .active_search_query()
            .is_some_and(|query| !query.is_empty());
        if let Some(query) = self.active_search_query_mut() {
            query.clear();
        }
        self.search_caret_utf16 = 0;
        self.search_marked = None;
        changed
    }

    /// Text input arrives through the IME handler, not `on_key_down`.
    fn after_search_edit(&mut self, cx: &mut Context<Self>) {
        // Typing shows the caret immediately and restarts the blink interval.
        self.start_search_caret_blink(cx);
        if self.selected == NavigationPanel::Search {
            self.run_search(cx);
        } else {
            cx.notify();
        }
    }

    pub fn observe_pdf_view(
        &mut self,
        pdf_view: &Entity<arc_pdf_canvas::PdfView>,
        cx: &mut Context<Self>,
    ) {
        self.pdf_view = Some(pdf_view.clone());
        self.page_count = pdf_view.read(cx).page_count();
        self.current_page = pdf_view.read(cx).current_page();
        let count = self.page_count;
        self.thumbnails = (0..count)
            .map(|_| super::thumbnail::Thumbnail {
                actor: self.actor.clone(),
                image: None,
                guard: None,
                in_flight: false,
            })
            .collect();
        self.page_subscription = Some(cx.subscribe(
            pdf_view,
            |this, _, event: &VisiblePageChanged, cx| {
                this.current_page = event.0;
                this.pending_thumbnail_scroll = true;
                this.ensure_visible_thumbnail(event.0, cx);
                cx.notify();
            },
        ));
        self.annotation_subscriptions.clear();
        self.annotation_subscriptions.push(cx.subscribe(
            pdf_view,
            |this, _, event: &AnnotationSelected, cx| {
                this.selected_annotation = Some((event.0.page.0 as usize, event.0.index));
                this.pending_annotation_scroll = true;
                cx.notify();
            },
        ));
        self.annotation_subscriptions.push(cx.subscribe(
            pdf_view,
            |this, _, _: &AnnotationSelectionCleared, cx| {
                this.selected_annotation = None;
                this.pending_annotation_scroll = false;
                cx.notify();
            },
        ));
        self.annotation_subscriptions.push(cx.subscribe(
            pdf_view,
            |this, _, _: &AnnotationEdited, cx| {
                this.annotation_previews.clear();
                this.annotation_preview_inflight.clear();
                // Only refresh when the list is actually visible. Otherwise
                // mark it stale and let select_panel reload it lazily.
                if this.selected == NavigationPanel::Annotations {
                    this.annotations_loaded = true;
                    this.load_annotations(cx);
                } else {
                    this.annotations_loaded = false;
                }
            },
        ));
        self.ensure_visible_thumbnail(self.current_page, cx);
        self.pending_thumbnail_scroll = true;
        self.annotations.clear();
        self.annotations_loaded = false;
        self.annotation_expanded.clear();
        self.selected_annotation = None;
        self.pending_annotation_scroll = false;
        self.annotation_previews.clear();
        self.annotation_preview_inflight.clear();
        self.outline_loaded = false;
        self.outline.clear();
        let selected = self.selected;
        if selected == NavigationPanel::Outline || selected == NavigationPanel::Annotations {
            // A new document invalidates both caches. Re-select the visible
            // tab so its lazy load runs even without another tab click.
            self.select_panel(selected, cx);
        }
        cx.notify();
    }

    /// Cached thumbnail image for the Pages organizer grid.
    pub fn thumbnail_image(&self, index: usize) -> Option<Arc<RenderImage>> {
        self.thumbnails.get(index)?.image.clone()
    }

    /// Page moves preserve rendered pixels, so rekey cached thumbnails to the
    /// new order instead of clearing them. Clearing here is what made every
    /// Pages tile fall back to its placeholder after a drag.
    pub fn reload_after_page_move(
        &mut self,
        pdf_view: &Entity<arc_pdf_canvas::PdfView>,
        from: usize,
        to: usize,
        cx: &mut Context<Self>,
    ) {
        self.pdf_view = Some(pdf_view.clone());
        self.page_count = pdf_view.read(cx).page_count();
        self.current_page = to.min(self.page_count.saturating_sub(1));
        self.pending_thumbnail_scroll = true;
        if from != to && from < self.thumbnails.len() && to < self.thumbnails.len() {
            let mut thumbnail = self.thumbnails.remove(from);
            // The old guard still carries the source page id; drop it so any
            // later request builds a guard for the new index.
            thumbnail.guard = None;
            thumbnail.in_flight = false;
            self.thumbnails.insert(to, thumbnail);
        }
        for index in 0..self.page_count {
            self.request_thumbnail(index, cx);
        }
        cx.notify();
    }

    /// Called by the PDF window on every frame; only stores the real pane width.
    pub fn set_sidebar_width(&mut self, width: Pixels) {
        self.sidebar_width = width;
    }

    fn select_panel(&mut self, panel: NavigationPanel, cx: &mut Context<Self>) {
        if panel != self.selected {
            let from = match self.tab_anim {
                Some(anim) => anim.to,
                None => self.selected as usize,
            };
            self.tab_anim = Some(TabIndicatorAnimation {
                from,
                to: panel as usize,
                started: Instant::now(),
            });
            self.selected = panel;
            cx.emit(NavigationPanelChanged(panel));
        }
        match panel {
            NavigationPanel::Outline if !self.outline_loaded => {
                self.outline_loaded = true;
                self.outline.load(self.actor.clone(), cx);
            }
            NavigationPanel::Bookmark if !self.bookmarks_loaded => {
                self.bookmarks_loaded = true;
                self.load_user_bookmarks(cx);
            }
            NavigationPanel::Layers if !self.layers_loaded => {
                self.layers_loaded = true;
                self.load_layers(cx);
            }
            NavigationPanel::Annotations if !self.annotations_loaded => {
                self.annotations_loaded = true;
                self.load_annotations(cx);
            }
            NavigationPanel::Search if !self.search_loaded => {
                self.search_loaded = true;
            }
            _ => {}
        }
        cx.notify();
    }

    fn render_panel_content(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        width: Pixels,
        viewport_height: Pixels,
        colors: &NavColors,
    ) -> AnyElement {
        match self.selected {
            NavigationPanel::Thumbnail => {
                let width = (width.as_f32() - 20.0).max(40.0);
                // Pin the scroll viewport's height so GPUI computes a positive
                // max_offset from the overflowing rows (same fix as PdfView).
                let list_height = (viewport_height.as_f32() - 58.0).max(80.0);
                let pending = std::mem::take(&mut self.pending_thumbnail_scroll);
                if pending {
                    // The list container has 10pt top/bottom padding; the rows
                    // only occupy the inner box, so pass the real visible
                    // height for edge pinning (otherwise the page-number label
                    // at the row bottom gets clipped at the viewport edge).
                    let visible_height = (list_height - 20.0).max(1.0);
                    self.ensure_selected_thumbnail_visible(width, visible_height, cx);
                }
                self.request_thumbnails_in_view(width, list_height, cx);
                let rows = (0..self.page_count)
                    .map(|i| self.render_thumbnail_row(i, width, cx, colors))
                    .collect::<Vec<_>>();
                div()
                    .id("thumbnail-list")
                    .w_full()
                    .h(px(list_height))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
                    .on_scroll(cx.listener(move |this, _, _, cx| {
                        this.request_thumbnails_in_view(width, list_height, cx);
                    }))
                    .p(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .children(rows)
                    .into_any_element()
            }
            NavigationPanel::Outline => {
                let list_height = (viewport_height.as_f32() - 62.0).max(80.0);
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(self.render_nav_search(
                        "outline-search",
                        "Search Outline",
                        NavSearchKind::Outline,
                        colors,
                        window,
                        cx,
                    ))
                    .child(self.outline.render(
                        cx,
                        self.outline_query.as_str(),
                        colors,
                        &self.focus,
                        px(list_height),
                    ))
                    .into_any_element()
            }
            NavigationPanel::Bookmark => {
                let list_height = (viewport_height.as_f32() - 62.0).max(80.0);
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(self.render_nav_search(
                        "bookmark-search",
                        "Search Bookmark",
                        NavSearchKind::Bookmark,
                        colors,
                        window,
                        cx,
                    ))
                    .child(self.render_bookmarks(cx, colors, px(list_height)))
                    .into_any_element()
            }
            NavigationPanel::Layers => {
                let list_height = (viewport_height.as_f32() - 58.0).max(80.0);
                self.render_layers(cx, colors, px(list_height))
            }
            NavigationPanel::Annotations => {
                // Same search field as the other tabs; the extra 20pt leaves
                // room for the bottom-right export control.
                let list_height = (viewport_height.as_f32() - 82.0).max(80.0);
                self.render_annotations(window, cx, colors, px(list_height))
            }
            NavigationPanel::Search => {
                let list_height = (viewport_height.as_f32() - 62.0).max(80.0);
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(self.render_nav_search(
                        "search-field",
                        "Search",
                        NavSearchKind::Search,
                        colors,
                        window,
                        cx,
                    ))
                    .child(self.render_search(cx, colors, px(list_height)))
                    .into_any_element()
            }
        }
    }

    /// Shared Swift-style search field for the outline/bookmark/annotation/search panes.
    pub(crate) fn render_nav_search(
        &self,
        id: &'static str,
        placeholder: &'static str,
        kind: NavSearchKind,
        colors: &NavColors,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let query = match kind {
            NavSearchKind::Outline => self.outline_query.as_str(),
            NavSearchKind::Bookmark => self.bookmark_query.as_str(),
            NavSearchKind::Search => self.search_query.as_str(),
            NavSearchKind::Annotations => self.annotation_query.as_str(),
        };
        let focused = self.search_focus.is_focused(window);
        let capture = self.search_capture.clone();
        let field = arc_pdf_canvas::editable_search_field(
            id,
            placeholder.into(),
            query,
            self.search_caret_utf16,
            self.search_caret_visible,
            focused,
            colors.dark,
            capture,
        )
        .mx(px(10.))
        .mt(px(10.))
        .cursor_text()
        // GPUI only dispatches keyboard events from the focused node; without
        // this handle the field can be painted but never receives typing.
        .track_focus(&self.search_focus)
        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
            window.focus(&this.search_focus.clone(), cx);
            let click_x = event.position().x;
            let capture = this.search_capture.clone();
            let query = match kind {
                NavSearchKind::Outline => this.outline_query.as_str(),
                NavSearchKind::Bookmark => this.bookmark_query.as_str(),
                NavSearchKind::Search => this.search_query.as_str(),
                NavSearchKind::Annotations => this.annotation_query.as_str(),
            }
            .to_string();
            let captured = capture.borrow().clone();
            if let Some(index) = caret_index_for_click(&query, captured.as_ref(), click_x) {
                this.search_caret_utf16 = index;
                this.search_marked = None;
            }
            this.start_search_caret_blink(cx);
        }))
        .on_key_down(
            cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                let modified = event.keystroke.modifiers.modified();
                let mut changed = false;
                let mut consumed = true;
                match key {
                    "backspace" if !modified => changed = this.delete_search_codepoint(true),
                    "delete" if !modified => changed = this.delete_search_codepoint(false),
                    "left" if !modified => {
                        this.move_search_caret(-1);
                        this.search_caret_visible = true;
                    }
                    "right" if !modified => {
                        this.move_search_caret(1);
                        this.search_caret_visible = true;
                    }
                    "home" if !modified => {
                        this.search_caret_utf16 = 0;
                        this.search_caret_visible = true;
                    }
                    "end" if !modified => {
                        this.search_caret_utf16 = utf16_len(this.active_search_query());
                        this.search_caret_visible = true;
                    }
                    "enter" => {
                        if kind == NavSearchKind::Search {
                            this.run_search_now(cx);
                        }
                        window.blur(cx);
                        this.stop_search_caret_blink();
                    }
                    "escape" => changed = this.clear_search_query(),
                    _ => consumed = false,
                }
                if changed {
                    this.after_search_edit(cx);
                    cx.notify();
                }
                if consumed {
                    cx.stop_propagation();
                }
            }),
        );

        // Register the native text-input handler for this focus handle so
        // printable keys and IME composition reach the field (NSSearchField).
        let focus = self.search_focus.clone();
        let entity = cx.entity();
        field
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        // The self-painted text view already captured its
                        // layout/bounds into `capture`; here we only register
                        // the native text-input handler on the field bounds.
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, entity.clone()),
                            cx,
                        );
                    },
                )
                .absolute()
                .inset(px(0.)),
            )
            .into_any_element()
    }
}

fn utf16_len(value: Option<&str>) -> usize {
    value.map(|text| text.encode_utf16().count()).unwrap_or(0)
}

/// Map a click to a UTF-16 caret offset using the layout captured during
/// paint (same font/size as rendering) — gpui-kit `resolve_mouse_position`.
fn caret_index_for_click(
    query: &str,
    captured: Option<&(Bounds<Pixels>, gpui::ShapedLine)>,
    click_x: Pixels,
) -> Option<usize> {
    let (bounds, layout) = captured?;
    // The captured bounds are the self-painted text view's own bounds, so the
    // pointer x is already relative to the first glyph (no icon/padding offset).
    let pointer_x = click_x - bounds.origin.x;
    Some(arc_pdf_canvas::search_caret_index_for_x(query, layout, 0.0, pointer_x))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum NavSearchKind {
    Outline,
    Bookmark,
    Search,
    Annotations,
}

/// Routes native text input (including IME composition) into the active
/// sidebar search field. Registered during paint by `render_nav_search`.
impl EntityInputHandler for NavigationPanelState {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        if !self.search_focus.is_focused(window) {
            return None;
        }
        let units: Vec<u16> = self.active_search_query()?.encode_utf16().collect();
        let start = range.start.min(units.len());
        let end = range.end.min(units.len()).max(start);
        *adjusted_range = Some(start..end);
        Some(String::from_utf16_lossy(&units[start..end]))
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        if !self.search_focus.is_focused(window) {
            return None;
        }
        let at = self.search_caret_utf16;
        Some(UTF16Selection {
            range: at..at,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        if !self.search_focus.is_focused(window) {
            return None;
        }
        let marked = self.search_marked.as_ref()?;
        let at = self.search_caret_utf16;
        Some(at..at + marked.encode_utf16().count())
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_marked.take().is_some() && self.search_focus.is_focused(window) {
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.search_focus.is_focused(window) {
            return;
        }
        let composing = self.search_marked.take().unwrap_or_default();
        let at = self.search_caret_utf16;
        let range = range.unwrap_or(at..at + composing.encode_utf16().count());
        self.search_caret_utf16 = self.replace_active_search_range(range, text);
        self.after_search_edit(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.search_focus.is_focused(window) {
            return;
        }
        self.search_marked = if new_text.is_empty() {
            None
        } else {
            Some(new_text.to_string())
        };
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        if !self.search_focus.is_focused(window) {
            return None;
        }
        // Anchor the IME candidate window at the field's text origin.
        Some(Bounds::new(
            gpui::point(
                element_bounds.origin.x + px(30.),
                element_bounds.origin.y + px(6.),
            ),
            gpui::size(px(1.), px(20.)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        if !self.search_focus.is_focused(window) {
            return None;
        }
        let query = self.active_search_query()?.to_string();
        let captured = self.search_capture.borrow().clone();
        caret_index_for_click(&query, captured.as_ref(), point.x)
    }

    fn accepts_text_input(&self, window: &mut Window, _cx: &mut Context<Self>) -> bool {
        self.search_focus.is_focused(window) && self.active_search_query().is_some()
    }
}

impl EventEmitter<NavigationEvent> for NavigationPanelState {}
impl EventEmitter<NavigationPanelChanged> for NavigationPanelState {}

impl Focusable for NavigationPanelState {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for NavigationPanelState {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = self.sidebar_width;
        let viewport_height = window.viewport_size().height;
        let colors = NavColors::new(matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        ));
        // Slide the segmented indicator between tabs. `request_animation_frame`
        // below drives the remaining frames until it reaches the target.
        let (indicator_pos, tab_animating) = match self.tab_anim {
            Some(anim) => {
                let t = anim.started.elapsed().as_secs_f32() / TAB_ANIM_DURATION.as_secs_f32();
                if t >= 1.0 {
                    self.tab_anim = None;
                    (anim.to as f32, false)
                } else {
                    let eased = 1.0 - (1.0 - t).powi(3);
                    (
                        anim.from as f32 + (anim.to as f32 - anim.from as f32) * eased,
                        true,
                    )
                }
            }
            None => (self.selected as usize as f32, false),
        };
        let tab_count = NavigationPanel::ALL.len() as f32;
        let track_width = (width.as_f32() - 16.0 - NAV_TAB_INSET_X * 2.0).max(tab_count);
        let tab_width = track_width / tab_count;
        let indicator_left = px(NAV_TAB_INSET_X + indicator_pos * tab_width);
        let tab_h = NAV_TAB_CONTAINER_H - NAV_TAB_INSET_Y * 2.0;

        div()
            .size_full()
            .flex()
            .flex_col()
            // Transparent: the window paints native glass underneath, as in
            // the Library sidebar. No painted background under the tabs.
            .bg(gpui::hsla(0., 0., 0., 0.))
            .child(
                div()
                    .relative()
                    .h(px(NAV_TAB_CONTAINER_H))
                    .flex_none()
                    .flex()
                    .mx(px(8.))
                    .mt(px(4.))
                    .px(px(NAV_TAB_INSET_X))
                    .rounded(px(16.))
                    .bg(colors.segmented_bg)
                    // Sliding selection pill, behind the tab icons.
                    .child(
                        div()
                            .absolute()
                            .left(indicator_left)
                            .top(px(NAV_TAB_INSET_Y))
                            .h(px(tab_h))
                            .w(px(tab_width))
                            .rounded(px(14.))
                            .bg(colors.indicator),
                    )
                    .children(NavigationPanel::ALL.into_iter().map(|panel| {
                        div()
                            .id(("nav-tab", panel as usize))
                            .relative()
                            .h(px(tab_h))
                            .mt(px(NAV_TAB_INSET_Y))
                            .flex_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .tip(panel.label(), None)
                            .child(
                                svg()
                                    .data(panel.icon())
                                    .size(px(16.))
                                    .text_color(colors.text),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_panel(panel, cx);
                                // Swift focuses the NSSearchField in viewDidAppear.
                                if panel == NavigationPanel::Search {
                                    window.focus(&this.search_focus.clone(), cx);
                                }
                            }))
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .child(self.render_panel_content(window, cx, width, viewport_height, &colors)),
            )
            .child(if tab_animating {
                gpui::canvas(
                    |_, _, _| {},
                    |_, _, window, _| window.request_animation_frame(),
                )
                .absolute()
                .size_0()
                .into_any_element()
            } else {
                div().size_0().into_any_element()
            })
    }
}
