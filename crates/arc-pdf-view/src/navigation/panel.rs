//! Left navigation panel with the Swift tab order.
//!
//! Reading-first migration: Thumbnail, Outline, Bookmark, Layers, Annotations
//! and Search are backed by send-safe snapshots from the PDFium actor.

use crate::pdf_view::VisiblePageChanged;
use arc_pdf_viewer::PdfiumActor;
use gpui::{
    div, px, AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, ParentElement, Pixels, Render, ScrollHandle,
    StatefulInteractiveElement, Styled, Subscription, Window,
};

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

    fn glyph(self) -> &'static str {
        match self {
            Self::Thumbnail => "▤",
            Self::Outline => "☰",
            Self::Bookmark => "⚑",
            Self::Layers => "▧",
            Self::Annotations => "✎",
            Self::Search => "⌕",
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

pub struct NavigationPanelController {
    pub(crate) selected: NavigationPanel,
    pub(crate) page_count: usize,
    pub(crate) current_page: usize,
    pub(crate) actor: PdfiumActor,
    pub(crate) thumbnails: Vec<super::thumbnail::Thumbnail>,
    pub(crate) scroll_handle: ScrollHandle,
    pub(crate) focus: FocusHandle,
    pub(crate) page_subscription: Option<Subscription>,
    pub(crate) outline: super::outline::OutlinePanel,
    pub(crate) user_bookmarks: Vec<arc_pdf_engine::UserBookmark>,
    pub(crate) bookmarks_loaded: bool,
    pub(crate) layers: Vec<arc_pdf_viewer::LayerSnapshot>,
    pub(crate) layers_loaded: bool,
    pub(crate) annotations: Vec<arc_pdf_engine::AnnotationSnapshot>,
    pub(crate) annotations_loaded: bool,
    pub(crate) search_query: String,
    pub(crate) search_hits: Vec<arc_pdf_engine::TextSearchHit>,
    pub(crate) search_loaded: bool,
    pub(crate) outline_loaded: bool,
}

impl NavigationPanelController {
    pub fn new(actor: PdfiumActor, cx: &mut Context<Self>) -> Self {
        Self {
            selected: NavigationPanel::Thumbnail,
            page_count: 0,
            current_page: 0,
            actor,
            thumbnails: Vec::new(),
            scroll_handle: ScrollHandle::new(),
            focus: cx.focus_handle(),
            page_subscription: None,
            outline: super::outline::OutlinePanel::new(),
            user_bookmarks: Vec::new(),
            bookmarks_loaded: false,
            layers: Vec::new(),
            layers_loaded: false,
            annotations: Vec::new(),
            annotations_loaded: false,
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
        self.ensure_visible_thumbnail(self.current_page, cx);
        cx.notify();
    }

    fn select_panel(&mut self, panel: NavigationPanel, cx: &mut Context<Self>) {
        self.selected = panel;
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

    fn render_panel_content(&self, cx: &Context<Self>, width: Pixels) -> AnyElement {
        match self.selected {
            NavigationPanel::Thumbnail => {
                let width = (width.as_f32() - 20.0).max(40.0);
                let rows = (0..self.page_count)
                    .map(|i| self.render_thumbnail_row(i, width, cx))
                    .collect::<Vec<_>>();
                div()
                    .id("thumbnail-list")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
                    .p(px(10.))
                    .flex().flex_col()
                    .gap(px(10.))
                    .children(rows)
                    .into_any_element()
            }
            NavigationPanel::Outline => self.outline.render(cx),
            NavigationPanel::Bookmark => self.render_bookmarks(cx),
            NavigationPanel::Layers => self.render_layers(cx),
            NavigationPanel::Annotations => self.render_annotations(cx),
            NavigationPanel::Search => self.render_search(cx),
        }
    }
}

impl EventEmitter<NavigationEvent> for NavigationPanelController {}

impl Focusable for NavigationPanelController {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for NavigationPanelController {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = window.viewport_size().width;
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(gpui::rgb(0x18_18_18))
            .child(
                div()
                    .h(px(40.))
                    .flex()
                    .items_center()
                    .justify_around()
                    .border_b_1()
                    .border_color(gpui::rgb(0x33_333333))
                    .children(NavigationPanel::ALL.into_iter().map(|panel| {
                        div()
                            .id(("nav-tab", panel as usize))
                            .px(px(8.))
                            .py(px(6.))
                            .rounded(px(4.))
                            .bg(if panel == self.selected {
                                gpui::hsla(0.0, 0.0, 0.16, 1.0)
                            } else {
                                gpui::hsla(0.0, 0.0, 0.0, 0.0)
                            })
                            .cursor_pointer()
                            .child(panel.glyph().to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_panel(panel, cx);
                            }))
                    })),
            )
            .child(div().flex_1().min_h(px(0.)).child(self.render_panel_content(cx, width)))
    }
}
