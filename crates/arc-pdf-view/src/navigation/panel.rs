//! Left navigation panel with the Swift tab order.
//!
//! Reading-first migration: Thumbnail, Outline, Bookmark, Layers, Annotations
//! and Search are backed by send-safe snapshots from the PDFium actor.

use super::annotations::{AnnotationKey, AnnotationPreview};
use crate::pdf_view::{
    AnnotationEdited, AnnotationSelected, AnnotationSelectionCleared, VisiblePageChanged,
};
use arc_pdf_runtime::PdfiumActor;
use gpui::{
    div, px, svg, AnyElement, App, Context, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement, IntoElement, ParentElement, Pixels, Render, RenderImage,
    ScrollHandle, StatefulInteractiveElement, Styled, Subscription, Window,
};
use crate::tooltip::TipExt;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

const NAV_THUMBNAIL_SVG: &[u8] = include_bytes!("../../../../assets/svg/nav_thumbnail.svg");
const NAV_OUTLINE_SVG: &[u8] = include_bytes!("../../../../assets/svg/nav_outline.svg");
const NAV_BOOKMARK_SVG: &[u8] = include_bytes!("../../../../assets/svg/nav_bookmark.svg");
const NAV_LAYERS_SVG: &[u8] = include_bytes!("../../../../assets/svg/nav_layers.svg");
const NAV_ANNOTATIONS_SVG: &[u8] = include_bytes!("../../../../assets/svg/nav_annotations.svg");
const NAV_SEARCH_SVG: &[u8] = include_bytes!("../../../../assets/svg/nav_search.svg");

/// Segmented tab geometry: the selection pill is inset from the container so
/// it reads as a distinct tab rather than bleeding into the track edges.
const NAV_TAB_CONTAINER_H: f32 = 38.0;
const NAV_TAB_INSET_X: f32 = 4.0;
const NAV_TAB_INSET_Y: f32 = 5.0;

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

pub enum NavigationEvent {
    SelectPage(usize),
    SelectPageWithOffset { page: usize, y: f32 },
    /// Select an annotation by its stable (page, index) identity. Ctrl/cmd
    /// click keeps the tool/session state intact; ordinary click selects and
    /// navigates, matching Swift's annotation list behaviour.
    SelectAnnotation {
        page: usize,
        index: usize,
        preserve_session: bool,
        subtype: arc_pdf_engine::AnnotationSubtype,
        rect: arc_pdf_core::Rect,
    },
    ToggleLayer { index: usize, visible: bool },
    SearchHighlight { page: usize, rect: arc_pdf_core::Rect },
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
    pub(crate) annotation_scroll_handle: ScrollHandle,
    pub(crate) focus: FocusHandle,
    pub(crate) page_subscription: Option<Subscription>,
    annotation_subscriptions: Vec<Subscription>,
    pub(crate) pdf_view: Option<Entity<crate::PdfView>>,
    pub(crate) sidebar_width: Pixels,
    pub(crate) outline: super::outline::OutlinePanel,
    pub(crate) user_bookmarks: Vec<arc_pdf_engine::UserBookmark>,
    pub(crate) bookmarks_loaded: bool,
    pub(crate) layers: Vec<arc_pdf_runtime::LayerSnapshot>,
    pub(crate) layers_loaded: bool,
    pub(crate) annotations: Vec<arc_pdf_engine::AnnotationSnapshot>,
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
    pub(crate) search_hits: Vec<arc_pdf_engine::TextSearchHit>,
    pub(crate) search_loaded: bool,
    pub(crate) outline_loaded: bool,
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
        }
    }

    pub fn observe_pdf_view(
        &mut self,
        pdf_view: &Entity<crate::PdfView>,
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
        self.page_subscription = Some(cx.subscribe(pdf_view, |this, _, event: &VisiblePageChanged, cx| {
            this.current_page = event.0;
            this.ensure_visible_thumbnail(event.0, cx);
            cx.notify();
        }));
        self.annotation_subscriptions.clear();
        self.annotation_subscriptions
            .push(cx.subscribe(pdf_view, |this, _, event: &AnnotationSelected, cx| {
                this.selected_annotation = Some((event.0.page.0 as usize, event.0.index));
                this.pending_annotation_scroll = true;
                cx.notify();
            }));
        self.annotation_subscriptions
            .push(cx.subscribe(pdf_view, |this, _, _: &AnnotationSelectionCleared, cx| {
                this.selected_annotation = None;
                this.pending_annotation_scroll = false;
                cx.notify();
            }));
        self.annotation_subscriptions
            .push(cx.subscribe(pdf_view, |this, _, _: &AnnotationEdited, cx| {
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
            }));
        self.ensure_visible_thumbnail(self.current_page, cx);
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
        pdf_view: &Entity<crate::PdfView>,
        from: usize,
        to: usize,
        cx: &mut Context<Self>,
    ) {
        self.pdf_view = Some(pdf_view.clone());
        self.page_count = pdf_view.read(cx).page_count();
        self.current_page = to.min(self.page_count.saturating_sub(1));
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
        cx: &Context<Self>,
    ) -> AnyElement {
        let query = match kind {
            NavSearchKind::Outline => self.outline_query.as_str(),
            NavSearchKind::Bookmark => self.bookmark_query.as_str(),
            NavSearchKind::Search => self.search_query.as_str(),
            NavSearchKind::Annotations => self.annotation_query.as_str(),
        };
        crate::search_field(id, placeholder, query, colors.dark)
            .mx(px(10.))
            .mt(px(10.))
            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                let changed = {
                    let field = match kind {
                        NavSearchKind::Outline => &mut this.outline_query,
                        NavSearchKind::Bookmark => &mut this.bookmark_query,
                        NavSearchKind::Search => &mut this.search_query,
                        NavSearchKind::Annotations => &mut this.annotation_query,
                    };
                    if event.keystroke.key == "Backspace" {
                        field.pop().is_some()
                    } else if let Some(ch) =
                        event.keystroke.key_char.as_ref().and_then(|s| s.chars().next())
                    {
                        field.push(ch);
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    if kind == NavSearchKind::Search {
                        this.run_search(cx);
                    }
                    cx.notify();
                }
            }))
            .into_any_element()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum NavSearchKind {
    Outline,
    Bookmark,
    Search,
    Annotations,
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
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_panel(panel, cx);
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
                gpui::canvas(|_, _, _| {}, |_, _, window, _| window.request_animation_frame())
                    .absolute()
                    .size_0()
                    .into_any_element()
            } else {
                div().size_0().into_any_element()
            })
    }
}
