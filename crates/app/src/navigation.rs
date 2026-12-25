use arc_pdf_model::{ContentGeneration, PageId, Size};
use arc_pdf_search::TextSearchHit;
use arc_pdf_worker::{ActorError, LayerSnapshot, PdfiumActor, RenderGuard};
use arc_pdfium::{AnnotationSnapshot, AnnotationSubtype, OutlineNode, Raster, UserBookmark};
use egui::{
    Align, Button, Color32, ColorImage, Context, Image, Pos2, Rect, Response, Sense, TextureHandle,
    Ui, UiBuilder, Vec2,
};
use futures::channel::oneshot;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::canvas::ReaderState;
use crate::pending_edit::EditRequest;
use crate::icons::white_icon;
use crate::theme::{accent_alpha, ACCENT, TOOLBAR_ICON_SIZE, TOOLBAR_ICON_TOP_INSET};

const HEADER_HEIGHT: f32 = 52.0;
const THUMB_SCALE: f32 = 2.0;
const THUMB_LIST_PAD: f32 = 10.0;
const THUMB_LIST_GAP: f32 = 10.0;
const ANNOT_COLORS: [(f32, f32, f32); 6] = [
    crate::workmode_toolbar::DEFAULT_MARKUP_COLOR,
    (0.93, 0.26, 0.35),
    (0.25, 0.78, 0.72),
    (0.38, 0.55, 0.93),
    (0.55, 0.85, 0.35),
    (0.93, 0.55, 0.20),
];

// Segmented tab geometry from `crates/navigation/src/panel.rs`.
const NAV_TAB_CONTAINER_H: f32 = 38.0;
const NAV_TAB_INSET_X: f32 = 4.0;
const NAV_TAB_INSET_Y: f32 = 3.0;
const NAV_TAB_MARGIN_X: f32 = 8.0;
const NAV_TAB_MARGIN_TOP: f32 = 4.0;
const NAV_TAB_ICON_SIZE: f32 = 16.0;
const NAV_TAB_ANIM: Duration = Duration::from_millis(180);

// Outline panel geometry from `crates/navigation/src/outline.rs`.
const OUTLINE_ROW_H: f32 = 24.0;
const OUTLINE_LIST_PAD_X: f32 = 10.0;
const OUTLINE_ROW_PAD_X: f32 = 6.0;
const OUTLINE_CHEVRON_W: f32 = 14.0;
const OUTLINE_DEPTH_STEP: f32 = 13.0;
const OUTLINE_SEARCH_H: f32 = 26.0;
const OUTLINE_SEARCH_RADIUS: f32 = 13.0;

const NAV_THUMBNAIL_SVG: &[u8] = include_bytes!("../../../assets/svg/nav_thumbnail.svg");
const NAV_OUTLINE_SVG: &[u8] = include_bytes!("../../../assets/svg/nav_outline.svg");
const NAV_BOOKMARK_SVG: &[u8] = include_bytes!("../../../assets/svg/nav_bookmark.svg");
const NAV_LAYERS_SVG: &[u8] = include_bytes!("../../../assets/svg/nav_layers.svg");
const NAV_ANNOTATIONS_SVG: &[u8] = include_bytes!("../../../assets/svg/nav_annotations.svg");
const NAV_SEARCH_SVG: &[u8] = include_bytes!("../../../assets/svg/nav_search.svg");
const SIDEBAR_SVG: &[u8] = include_bytes!("../../../assets/svg/toolbar_sidebar.svg");
const AI_SVG: &[u8] = include_bytes!("../../../assets/svg/toolbar_ai.svg");
const OUTLINE_ARROW_SVG: &[u8] = include_bytes!("../../../assets/svg/arrow.svg");
const ANNOT_NOTE_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_note.svg");
const ANNOT_HIGHLIGHT_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_highlight.svg");
const ANNOT_UNDERLINE_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_underline.svg");
const ANNOT_SQUIGGLY_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_squiggly.svg");
const ANNOT_STRIKEOUT_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_strikeout.svg");
const ANNOT_EXPORT_SVG: &[u8] = include_bytes!("../../../assets/svg/export.svg");
const ANNOT_SECTION_CHEVRON_SVG: &[u8] =
    include_bytes!("../../../assets/svg/section_chevron_down.svg");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavPanel {
    Thumbnail,
    Outline,
    Bookmark,
    Layers,
    Annotations,
    Search,
}

impl NavPanel {
    const ALL: [Self; 6] = [
        Self::Thumbnail,
        Self::Outline,
        Self::Bookmark,
        Self::Layers,
        Self::Annotations,
        Self::Search,
    ];

}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Icon {
    Thumbnail,
    Outline,
    Bookmark,
    Layers,
    Annotations,
    Search,
    Sidebar,
    Ai,
}

#[derive(Clone)]
struct IconSet {
    textures: HashMap<Icon, TextureHandle>,
    outline_chevron: Option<TextureHandle>,
    annot: HashMap<&'static str, TextureHandle>,
}

impl IconSet {
    fn new(ctx: &Context) -> Self {
        let mut textures = HashMap::new();
        for (icon, bytes, name) in [
            (Icon::Thumbnail, NAV_THUMBNAIL_SVG, "nav_thumbnail"),
            (Icon::Outline, NAV_OUTLINE_SVG, "nav_outline"),
            (Icon::Bookmark, NAV_BOOKMARK_SVG, "nav_bookmark"),
            (Icon::Layers, NAV_LAYERS_SVG, "nav_layers"),
            (Icon::Annotations, NAV_ANNOTATIONS_SVG, "nav_annotations"),
            (Icon::Search, NAV_SEARCH_SVG, "nav_search"),
            (Icon::Sidebar, SIDEBAR_SVG, "nav_sidebar"),
            (Icon::Ai, AI_SVG, "nav_ai"),
        ] {
            if let Some(texture) = white_icon(ctx, bytes, name, TOOLBAR_ICON_SIZE) {
                textures.insert(icon, texture);
            }
        }
        let mut annot = HashMap::new();
        for (name, bytes) in [
            ("note", ANNOT_NOTE_SVG),
            ("highlight", ANNOT_HIGHLIGHT_SVG),
            ("underline", ANNOT_UNDERLINE_SVG),
            ("squiggly", ANNOT_SQUIGGLY_SVG),
            ("strikeout", ANNOT_STRIKEOUT_SVG),
            ("export", ANNOT_EXPORT_SVG),
            ("chevron", ANNOT_SECTION_CHEVRON_SVG),
        ] {
            if let Some(texture) = white_icon(ctx, bytes, name, 18.0) {
                annot.insert(name, texture);
            }
        }
        Self {
            textures,
            outline_chevron: white_icon(ctx, OUTLINE_ARROW_SVG, "nav_outline_chevron", OUTLINE_CHEVRON_W),
            annot,
        }
    }

    fn button(self_: &Self, ui: &mut Ui, icon: Icon, hover: &str, selected: bool) -> Response {
        let Some(texture) = self_.textures.get(&icon) else {
            return ui.button(hover);
        };
        let color = if selected {
            ui.visuals().widgets.active.text_color()
        } else {
            ui.visuals().text_color()
        };
        let image = Image::new(texture)
            .fit_to_exact_size(Vec2::splat(TOOLBAR_ICON_SIZE))
            .tint(color);
        if selected {
            ui.add(Button::new(image).frame(false).selected(true))
        } else {
            ui.add(Button::new(image).frame(false))
        }
        .on_hover_text(hover)
    }
}

#[derive(Clone)]
struct OutlineRowView {
    path: Vec<usize>,
    title: String,
    depth: usize,
    page: Option<PageId>,
    y: f32,
    has_children: bool,
    expanded: bool,
    matches: bool,
}

fn collect_outline_rows(
    nodes: &[OutlineNode],
    path: &mut Vec<usize>,
    depth: usize,
    query: &str,
    collapsed: &HashSet<Vec<usize>>,
    rows: &mut Vec<OutlineRowView>,
) {
    for (index, node) in nodes.iter().enumerate() {
        path.push(index);
        let matches = query.is_empty() || node.title.to_lowercase().contains(query);
        let include = matches
            || (!query.is_empty()
                && node
                    .children
                    .iter()
                    .any(|child| outline_subtree_matches(child, query)));
        if include {
            let expanded = query.is_empty() || !collapsed.contains(path.as_slice());
            rows.push(OutlineRowView {
                path: path.clone(),
                title: node.title.clone(),
                depth,
                page: node.page,
                y: node.destination_y,
                has_children: !node.children.is_empty(),
                expanded,
                matches,
            });
            if expanded {
                collect_outline_rows(&node.children, path, depth + 1, query, collapsed, rows);
            }
        }
        path.pop();
    }
}

fn outline_subtree_matches(node: &OutlineNode, query: &str) -> bool {
    node.title.to_lowercase().contains(query)
        || node
            .children
            .iter()
            .any(|child| outline_subtree_matches(child, query))
}

pub struct NavigationState {
    selected: NavPanel,
    tab_indicator_from: f32,
    tab_indicator_started: Option<Instant>,
    collapse_requested: bool,
    toggle_ai_requested: bool,
    page_count: usize,
    generation: u64,
    page_sizes: Vec<Size>,
    icons: Option<IconSet>,
    outline: Vec<OutlineNode>,
    outline_query: String,
    outline_collapsed: HashSet<Vec<usize>>,
    outline_selected: Option<Vec<usize>>,
    outline_loaded: bool,
    outline_rx: Option<oneshot::Receiver<Result<Vec<OutlineNode>, ActorError>>>,
    bookmarks: Vec<UserBookmark>,
    bookmark_query: String,
    bookmarks_loaded: bool,
    bookmarks_rx: Option<oneshot::Receiver<Result<Vec<UserBookmark>, ActorError>>>,
    bookmark_toggle_rx: Option<oneshot::Receiver<Result<bool, ActorError>>>,
    layers: Vec<LayerSnapshot>,
    layers_loaded: bool,
    layers_rx: Option<oneshot::Receiver<Result<Vec<LayerSnapshot>, ActorError>>>,
    layer_toggle_rx: Option<oneshot::Receiver<Result<(), ActorError>>>,
    annotations: Vec<AnnotationSnapshot>,
    annotations_loaded: bool,
    annotations_rx: Option<oneshot::Receiver<Result<Vec<AnnotationSnapshot>, ActorError>>>,
    hits: Vec<TextSearchHit>,
    search_query: String,
    search_debounce_until: Option<Instant>,
    search_last_query: String,
    annotation_query: String,
    annotation_expanded: HashSet<usize>,
    annotation_selected: Option<(usize, usize)>,
    annotation_export_open: bool,
    annotation_panel_request: Option<(
        usize,
        usize,
        String,
        Color32,
        crate::overlays::AnnotationPanelStyle,
    )>,
    annotation_color_rx: Option<(
        oneshot::Receiver<Result<Option<arc_pdf_model::AnnotationState>, ActorError>>,
        PageId,
        usize,
        (f32, f32, f32),
    )>,
    search_rx: Option<oneshot::Receiver<Result<Vec<TextSearchHit>, ActorError>>>,
    thumbs: HashMap<usize, TextureHandle>,
    thumb_rx: HashMap<usize, oneshot::Receiver<Result<Raster, ActorError>>>,
    thumb_pending: HashSet<usize>,
    last_scrolled_page: Option<usize>,
    pending_instant_scroll: bool,
    empty_area: Rect,
}

impl NavigationState {
    pub fn new() -> Self {
        Self {
            selected: NavPanel::Thumbnail,
            tab_indicator_from: 0.0,
            tab_indicator_started: None,
            collapse_requested: false,
            toggle_ai_requested: false,
            page_count: 0,
            generation: 0,
            page_sizes: Vec::new(),
            icons: None,
            outline: Vec::new(),
            outline_query: String::new(),
            outline_collapsed: HashSet::new(),
            outline_selected: None,
            outline_loaded: false,
            outline_rx: None,
            bookmarks: Vec::new(),
            bookmark_query: String::new(),
            bookmarks_loaded: false,
            bookmarks_rx: None,
            bookmark_toggle_rx: None,
            layers: Vec::new(),
            layers_loaded: false,
            layers_rx: None,
            layer_toggle_rx: None,
            annotations: Vec::new(),
            annotations_loaded: false,
            annotations_rx: None,
            hits: Vec::new(),
            search_query: String::new(),
            search_debounce_until: None,
            search_last_query: String::new(),
            annotation_query: String::new(),
            annotation_expanded: HashSet::new(),
            annotation_selected: None,
            annotation_export_open: false,
            annotation_panel_request: None,
            annotation_color_rx: None,
            search_rx: None,
            thumbs: HashMap::new(),
            thumb_rx: HashMap::new(),
            thumb_pending: HashSet::new(),
            last_scrolled_page: None,
            pending_instant_scroll: false,
            empty_area: Rect::ZERO,
        }
    }

    pub fn select_search_panel(&mut self) {
        self.selected = NavPanel::Search;
        self.tab_indicator_from = self.tab_indicator_to();
    }

    fn tab_indicator_to(&self) -> f32 {
        match self.selected {
            NavPanel::Thumbnail => 0.0,
            NavPanel::Outline => 1.0,
            NavPanel::Bookmark => 2.0,
            NavPanel::Layers => 3.0,
            NavPanel::Annotations => 4.0,
            NavPanel::Search => 5.0,
        }
    }

    pub fn annotations_text(&self) -> String {
        self.annotations
            .iter()
            .map(|annotation| {
                format!(
                    "Page {} {}: {}",
                    annotation.page.0 + 1,
                    format!("{:?}", annotation.subtype),
                    annotation.contents
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn bookmarks_text(&self) -> String {
        self.bookmarks
            .iter()
            .map(|bookmark| {
                format!(
                    "{} — p.{}",
                    bookmark.title,
                    bookmark.page.map(|page| page.0 + 1).unwrap_or(0)
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn thumbnail(&self, page: usize) -> Option<TextureHandle> {
        self.thumbs.get(&page).cloned()
    }

    pub fn request_thumbnails(&mut self, actor: &PdfiumActor, pages: impl IntoIterator<Item = usize>) {
        for page in pages {
            self.request_thumb(actor, page);
        }
    }

    pub fn take_collapse_request(&mut self) -> bool {
        std::mem::take(&mut self.collapse_requested)
    }

    pub fn take_toggle_ai_request(&mut self) -> bool {
        std::mem::take(&mut self.toggle_ai_requested)
    }

    pub fn take_annotation_panel_request(
        &mut self,
    ) -> Option<(
        usize,
        usize,
        String,
        Color32,
        crate::overlays::AnnotationPanelStyle,
    )> {
        self.annotation_panel_request.take()
    }

    pub fn annotation_selected(&self) -> Option<(usize, usize)> {
        self.annotation_selected
    }

    pub fn set_annotation_selected(&mut self, key: Option<(usize, usize)>) {
        self.annotation_selected = key;
    }

    pub fn invalidate_annotations(&mut self) {
        self.annotations_loaded = false;
        self.annotations_rx = None;
    }

    pub fn invalidate_bookmarks(&mut self) {
        self.bookmarks_loaded = false;
        self.bookmarks_rx = None;
    }

    pub fn set_document(&mut self, page_count: usize, page_sizes: Vec<Size>, generation: u64) {
        self.page_count = page_count;
        self.page_sizes = page_sizes;
        self.generation = generation;
        self.outline_loaded = false;
        self.bookmarks_loaded = false;
        self.layers_loaded = false;
        self.annotations_loaded = false;
        self.outline.clear();
        self.outline_collapsed.clear();
        self.outline_selected = None;
        self.bookmarks.clear();
        self.bookmark_query.clear();
        self.layers.clear();
        self.annotations.clear();
        self.hits.clear();
        self.search_query.clear();
        self.search_last_query.clear();
        self.search_debounce_until = None;
        self.annotation_query.clear();
        self.annotation_expanded.clear();
        self.annotation_selected = None;
        self.annotation_color_rx = None;
        self.thumbs.clear();
        self.thumb_rx.clear();
        self.thumb_pending.clear();
        self.last_scrolled_page = None;
        self.pending_instant_scroll = true;
    }

    pub fn reload_after_page_move(
        &mut self,
        page_count: usize,
        page_sizes: Vec<Size>,
        generation: u64,
        from: usize,
        to: usize,
    ) {
        self.page_count = page_count;
        self.page_sizes = page_sizes;
        self.generation = generation;
        if from != to && from < self.thumbs.len() && to < self.thumbs.len() {
            if let Some(thumb) = self.thumbs.remove(&from) {
                self.thumbs.insert(to, thumb);
            }
        }
        self.thumb_rx.clear();
        self.thumb_pending.clear();
        self.last_scrolled_page = Some(to);
    }

    fn header_buttons_ui(ui: &mut Ui, header_rect: Rect, icons: &IconSet) -> (bool, bool) {
        // Keep the full header height for the tab strip below, but place the
        // icons at the shared distance from the top of the window.
        let icon_top = header_rect.min.y + TOOLBAR_ICON_TOP_INSET;
        let buttons_rect = Rect::from_min_max(
            Pos2::new(header_rect.min.x, icon_top),
            Pos2::new(header_rect.max.x, icon_top + TOOLBAR_ICON_SIZE),
        );
        let mut toggle_ai = false;
        let mut collapse = false;
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(buttons_rect)
                .layout(egui::Layout::right_to_left(Align::Center)),
            |ui| {
                ui.add_space(12.0);
                if IconSet::button(icons, ui, Icon::Ai, "Toggle AI Chat", false).clicked() {
                    toggle_ai = true;
                }
                if IconSet::button(icons, ui, Icon::Sidebar, "Hide Sidebar (⌘⌥B)", true).clicked() {
                    collapse = true;
                }
            },
        );
        // Run last so the cursor ends at the bottom of the full header, not
        // the bottom of the shorter icon row.
        ui.advance_cursor_after_rect(header_rect);
        (toggle_ai, collapse)
    }

    pub fn ui(&mut self, ui: &mut Ui, actor: &PdfiumActor, reader: Option<&mut ReaderState>) {
        let ctx = ui.ctx().clone();
        let icons = self
            .icons
            .get_or_insert_with(|| IconSet::new(&ctx));
        let _ = icons;

        let header_rect = Rect::from_min_size(ui.max_rect().min, Vec2::new(ui.available_width(), HEADER_HEIGHT));
        let icons = self.icons.as_ref().expect("icons initialized");
        let (toggle_ai, collapse) = Self::header_buttons_ui(ui, header_rect, icons);
        if toggle_ai {
            self.toggle_ai_requested = true;
        }
        if collapse {
            self.collapse_requested = true;
        }

        self.tab_strip(ui);
        self.empty_area = Rect::from_min_max(
            Pos2::new(ui.max_rect().min.x, ui.cursor().min.y),
            ui.max_rect().max,
        );
        let current_page = reader.as_ref().map(|reader| reader.current_page());
        let output = crate::scrollbar::ArcScrollArea::vertical()
            .id_salt("pdf_navigation")
            .show_output(ui, |ui| match self.selected {
            NavPanel::Thumbnail => self.thumbnail_panel(ui, actor, reader),
            NavPanel::Outline => self.outline_panel(ui, reader),
            NavPanel::Bookmark => self.bookmark_panel(ui, actor, reader),
            NavPanel::Layers => self.layers_panel(ui, actor),
            NavPanel::Annotations => self.annotation_panel(ui, actor, reader),
            NavPanel::Search => self.search_panel(ui, actor, reader),
        });
        crate::logger::layout_log_throttled(
            "nav-thumb",
            8,
            format_args!(
                "max_rect={:?} clip={:?} offset={:.3} vel={:.3} current_page={:?} last_scrolled_page={:?}",
                ui.max_rect(),
                ui.clip_rect(),
                output.state.clamped_offset().y,
                output.state.velocity().y,
                current_page,
                self.last_scrolled_page
            ),
        );
    }

    fn tab_strip(&mut self, ui: &mut Ui) {
        let icons = self.icons.as_ref().expect("icons initialized");
        let now = Instant::now();
        let target = self.selected as usize as f32;
        let indicator_pos = match self.tab_indicator_started {
            Some(started) => {
                let t = started.elapsed().as_secs_f32() / NAV_TAB_ANIM.as_secs_f32();
                if t >= 1.0 {
                    self.tab_indicator_started = None;
                    target
                } else {
                    let eased = 1.0 - (1.0 - t).powi(3);
                    self.tab_indicator_from
                        + (target - self.tab_indicator_from) * eased
                }
            }
            None => target,
        };
        if self.tab_indicator_started.is_some() {
            ui.ctx().request_repaint();
        }

        let tab_count = NavPanel::ALL.len() as f32;
        let track_width =
            (ui.available_width() - 2.0 * NAV_TAB_MARGIN_X - 2.0 * NAV_TAB_INSET_X).max(tab_count);
        let tab_width = track_width / tab_count;
        let tab_h = NAV_TAB_CONTAINER_H - 2.0 * NAV_TAB_INSET_Y;
        let cursor = ui.cursor().min;
        let track_rect = Rect::from_min_size(
            Pos2::new(
                cursor.x + NAV_TAB_MARGIN_X,
                cursor.y + NAV_TAB_MARGIN_TOP,
            ),
            Vec2::new(track_width + 2.0 * NAV_TAB_INSET_X, NAV_TAB_CONTAINER_H),
        );

        let dark = ui.visuals().dark_mode;
        let track_bg = if dark {
            Color32::from_rgb(0x32, 0x32, 0x32)
        } else {
            Color32::from_rgb(0xEF, 0xEF, 0xEF)
        };
        let indicator_bg = if dark {
            Color32::from_white_alpha(38)
        } else {
            Color32::WHITE
        };
        let icon_color = if dark {
            Color32::from_rgb(0xE7, 0xE7, 0xE7)
        } else {
            Color32::from_rgb(0x1D, 0x1D, 0x1F)
        };

        ui.painter().rect_filled(track_rect, 16.0, track_bg);
        ui.painter().rect_filled(
            Rect::from_min_size(
                Pos2::new(
                    track_rect.min.x + NAV_TAB_INSET_X + indicator_pos * tab_width,
                    track_rect.min.y + NAV_TAB_INSET_Y,
                ),
                Vec2::new(tab_width, tab_h),
            ),
            14.0,
            indicator_bg,
        );

        for (index, panel) in NavPanel::ALL.iter().enumerate() {
            let rect = Rect::from_min_size(
                Pos2::new(
                    track_rect.min.x + NAV_TAB_INSET_X + index as f32 * tab_width,
                    track_rect.min.y + NAV_TAB_INSET_Y,
                ),
                Vec2::new(tab_width, tab_h),
            );
            let icon = match panel {
                NavPanel::Thumbnail => Icon::Thumbnail,
                NavPanel::Outline => Icon::Outline,
                NavPanel::Bookmark => Icon::Bookmark,
                NavPanel::Layers => Icon::Layers,
                NavPanel::Annotations => Icon::Annotations,
                NavPanel::Search => Icon::Search,
            };
            let response = ui.interact(rect, ui.make_persistent_id(("nav-tab", index)), Sense::click());
            if let Some(texture) = icons.textures.get(&icon) {
                ui.painter().image(
                    texture.id(),
                    Rect::from_center_size(rect.center(), Vec2::splat(NAV_TAB_ICON_SIZE)),
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    icon_color,
                );
            }
            if response.on_hover_text(panel_label(*panel)).clicked() {
                self.tab_indicator_from = indicator_pos;
                self.tab_indicator_started = Some(now);
                self.selected = *panel;
            }
        }
        ui.advance_cursor_after_rect(Rect::from_min_size(
            track_rect.min,
            Vec2::new(track_rect.width(), track_rect.height() + NAV_TAB_MARGIN_TOP),
        ));
    }

    pub fn poll(&mut self, actor: &PdfiumActor, ctx: &Context, reader: Option<&mut ReaderState>) {
        // Old `run_search` starts 500ms after the last keystroke.
        if let Some(until) = self.search_debounce_until {
            if Instant::now() >= until {
                self.search_debounce_until = None;
                if self.search_query.trim().is_empty() {
                    self.hits.clear();
                    self.search_last_query.clear();
                } else if self.search_query != self.search_last_query {
                    self.search_last_query = self.search_query.clone();
                    self.search_rx = Some(actor.search(self.search_query.clone()));
                }
            }
        }
        if self.outline_rx.is_none() && !self.outline_loaded {
            self.outline_rx = Some(actor.outline());
        }
        if let Some(mut rx) = self.outline_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(value))) => {
                    self.outline = value;
                    self.outline_loaded = true;
                    ctx.request_repaint();
                }
                Ok(Some(Err(error))) => log::debug!("outline failed: {error}"),
                Ok(None) => self.outline_rx = Some(rx),
                Err(_) => {}
            }
        }

        if self.bookmarks_rx.is_none() && !self.bookmarks_loaded {
            self.bookmarks_rx = Some(actor.user_bookmarks());
        }
        if let Some(mut rx) = self.bookmarks_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(value))) => {
                    self.bookmarks = value;
                    self.bookmarks_loaded = true;
                    ctx.request_repaint();
                }
                Ok(Some(Err(error))) => log::debug!("bookmarks failed: {error}"),
                Ok(None) => self.bookmarks_rx = Some(rx),
                Err(_) => {}
            }
        }

        if let Some(mut rx) = self.bookmark_toggle_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(_))) => {
                    self.bookmarks_loaded = false;
                    self.bookmarks_rx = Some(actor.user_bookmarks());
                    ctx.request_repaint();
                }
                Ok(Some(Err(error))) => log::debug!("bookmark toggle failed: {error}"),
                Ok(None) => self.bookmark_toggle_rx = Some(rx),
                Err(_) => {}
            }
        }

        if self.layers_rx.is_none() && !self.layers_loaded {
            self.layers_rx = Some(actor.layers());
        }
        if let Some(mut rx) = self.layers_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(value))) => {
                    self.layers = value;
                    self.layers_loaded = true;
                    ctx.request_repaint();
                }
                Ok(Some(Err(error))) => log::debug!("layers failed: {error}"),
                Ok(None) => self.layers_rx = Some(rx),
                Err(_) => {}
            }
        }

        if let Some(mut rx) = self.layer_toggle_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(_))) => {
                    self.layers_loaded = false;
                    self.layers_rx = Some(actor.layers());
                    ctx.request_repaint();
                }
                Ok(Some(Err(error))) => log::debug!("layer toggle failed: {error}"),
                Ok(None) => self.layer_toggle_rx = Some(rx),
                Err(_) => {}
            }
        }

        if self.annotations_rx.is_none() && !self.annotations_loaded {
            self.annotations_rx = Some(actor.annotations());
        }
        if let Some(mut rx) = self.annotations_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(value))) => {
                    self.annotations = value;
                    self.annotations_loaded = true;
                    ctx.request_repaint();
                }
                Ok(Some(Err(error))) => log::debug!("annotations failed: {error}"),
                Ok(None) => self.annotations_rx = Some(rx),
                Err(_) => {}
            }
        }

        if let Some((mut rx, page, index, color)) = self.annotation_color_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(Some(mut state)))) => {
                    state.color = color;
                    if let Some(reader) = reader {
                        reader.enqueue_edit(EditRequest::UpdateAnnotation {
                            page,
                            index,
                            state,
                        });
                    }
                    ctx.request_repaint();
                }
                Ok(Some(Ok(None))) => {}
                Ok(Some(Err(error))) => log::debug!("annotation state failed: {error}"),
                Ok(None) => {
                    self.annotation_color_rx = Some((rx, page, index, color));
                }
                Err(_) => {}
            }
        }

        if let Some(mut rx) = self.search_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(value))) => {
                    self.hits = value;
                    ctx.request_repaint();
                }
                Ok(Some(Err(error))) => log::debug!("sidebar search failed: {error}"),
                Ok(None) => self.search_rx = Some(rx),
                Err(_) => {}
            }
        }

        let mut ready = Vec::new();
        for (page, rx) in &mut self.thumb_rx {
            match rx.try_recv() {
                Ok(Some(Ok(raster))) => {
                    let image = raster_image(&raster);
                    let texture = crate::canvas::load_bounded_texture(
                        ctx,
                        format!("nav-thumb-{page}"),
                        image,
                    );
                    self.thumbs.insert(*page, texture);
                    ready.push(*page);
                    ctx.request_repaint();
                }
                Ok(Some(Err(error))) => {
                    log::debug!("thumbnail {page} failed: {error}");
                    ready.push(*page);
                }
                Ok(None) => {}
                Err(_) => ready.push(*page),
            }
        }
        for page in ready {
            self.thumb_rx.remove(&page);
            self.thumb_pending.remove(&page);
        }
    }

    fn request_thumb(&mut self, actor: &PdfiumActor, page: usize) {
        if self.thumbs.contains_key(&page) || self.thumb_pending.contains(&page) {
            return;
        }
        if page >= self.page_count {
            return;
        }
        let guard = RenderGuard::with_generation(true, ContentGeneration(self.generation));
        let rx = actor.render_page(PageId(page as u32), THUMB_SCALE, guard);
        self.thumb_rx.insert(page, rx);
        self.thumb_pending.insert(page);
    }

    fn thumbnail_panel(
        &mut self,
        ui: &mut Ui,
        actor: &PdfiumActor,
        mut reader: Option<&mut ReaderState>,
    ) {
        let current_page = reader.as_ref().map(|reader| reader.current_page());
        let dark = ui.visuals().dark_mode;
        let text_color = if dark {
            Color32::from_rgb(0xE7, 0xE7, 0xE7)
        } else {
            Color32::from_rgb(0x1D, 0x1D, 0x1F)
        };
        let surface = if dark {
            Color32::from_rgb(0x2E, 0x2E, 0x2E)
        } else {
            Color32::WHITE
        };
        let list_left = ui.max_rect().min.x + THUMB_LIST_PAD;
        let row_width = (ui.max_rect().width() - 2.0 * THUMB_LIST_PAD).max(40.0);
        ui.add_space(THUMB_LIST_PAD);

        for page in 0..self.page_count {
            let ratio = self
                .page_sizes
                .get(page)
                .map(|size| {
                    if size.width > 0.0 {
                        size.height / size.width
                    } else {
                        1.4
                    }
                })
                .unwrap_or(1.4);
            let row_height = (ratio * row_width + 20.0 + 1.0).max(24.0);
            let background_height = (row_height - 20.0 - 1.0).max(0.0);
            let page_height = (background_height - 16.0).max(0.0);
            let y = ui.cursor().min.y;
            let row = Rect::from_min_size(
                Pos2::new(list_left, y),
                Vec2::new(row_width, row_height),
            );
            if ui.clip_rect().intersects(row) {
                self.request_thumb(actor, page);
            }

            let response = ui.interact(
                row,
                ui.make_persistent_id(("nav-thumb-row", page)),
                Sense::click(),
            );
            let selected = current_page == Some(page);
            let ring = Rect::from_min_size(
                Pos2::new(row.min.x + 3.0, row.min.y + 3.0),
                Vec2::new((row_width - 6.0).max(1.0), page_height + 10.0),
            );
            if selected {
                ui.painter().rect_filled(ring, 11.0, ACCENT);
            } else if response.hovered() {
                ui.painter().rect_filled(ring, 11.0, accent_alpha(77));
            }

            let image_rect = Rect::from_min_size(
                Pos2::new(row.min.x + 8.0, row.min.y + 8.0),
                Vec2::new((row_width - 16.0).max(1.0), page_height.max(1.0)),
            );
            ui.painter().rect_filled(image_rect, 6.0, surface);
            if let Some(texture) = self.thumbs.get(&page) {
                ui.painter().add(
                    egui::epaint::RectShape::filled(image_rect, 6.0, surface).with_texture(
                        texture.id(),
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    ),
                );
            }
            ui.painter().text(
                Pos2::new(row.min.x + row_width * 0.5, row.min.y + background_height + 10.0),
                egui::Align2::CENTER_CENTER,
                format!("{}", page + 1),
                egui::FontId::proportional(13.0),
                text_color,
            );

            if selected && self.last_scrolled_page != Some(page) {
                let align = if row.top() < ui.clip_rect().top() {
                    Align::TOP
                } else if row.bottom() > ui.clip_rect().bottom() {
                    Align::BOTTOM
                } else {
                    Align::Center
                };
                if self.pending_instant_scroll {
                    ui.scroll_to_rect_animation(
                        row,
                        Some(align),
                        egui::style::ScrollAnimation::none(),
                    );
                    self.pending_instant_scroll = false;
                } else {
                    ui.scroll_to_rect(row, Some(align));
                }
                self.last_scrolled_page = Some(page);
            }
            if response.clicked() {
                if let Some(reader) = reader.as_mut() {
                    reader.go_to_page(page);
                }
            }
            ui.advance_cursor_after_rect(Rect::from_min_size(
                Pos2::new(list_left, y),
                Vec2::new(row_width, row_height + THUMB_LIST_GAP),
            ));
        }
    }

    fn outline_panel(&mut self, ui: &mut Ui, mut reader: Option<&mut ReaderState>) {
        let icons = self.icons.as_ref().expect("icons initialized");
        let (muted, text_color, accent) =
            nav_search_field(ui, icons, &mut self.outline_query, "Search Outline");
        let hover_color = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 46);

        let query = self.outline_query.to_lowercase();
        let mut path = Vec::new();
        let mut rows = Vec::new();
        collect_outline_rows(
            &self.outline,
            &mut path,
            0,
            &query,
            &self.outline_collapsed,
            &mut rows,
        );

        if rows.is_empty() {
            let message = if self.outline_query.is_empty() {
                "No Outlines"
            } else {
                "No Matches"
            };
            nav_empty_state(ui, self.empty_area, message, muted);
            return;
        }

        let list_left = ui.max_rect().min.x + OUTLINE_LIST_PAD_X;
        let row_width = (ui.max_rect().width() - 2.0 * OUTLINE_LIST_PAD_X).max(40.0);
        let searching = !query.is_empty();
        for row in &rows {
            let y = ui.cursor().min.y;
            let row_rect = Rect::from_min_size(
                Pos2::new(list_left, y),
                Vec2::new(row_width, OUTLINE_ROW_H),
            );
            let row_response = ui.interact(
                row_rect,
                ui.make_persistent_id(("nav-outline-row", row.path.clone())),
                Sense::click(),
            );
            let selected = self.outline_selected.as_ref() == Some(&row.path);
            if selected || row_response.hovered() {
                ui.painter().rect_filled(row_rect, 6.0, hover_color);
            }

            let mut chevron_clicked = false;
            if row.has_children {
                let chevron_rect = Rect::from_min_size(
                    Pos2::new(
                        row_rect.min.x + OUTLINE_ROW_PAD_X,
                        row_rect.center().y - OUTLINE_CHEVRON_W * 0.5,
                    ),
                    Vec2::splat(OUTLINE_CHEVRON_W),
                );
                if let Some(texture) = icons.outline_chevron.as_ref() {
                    let angle = if row.expanded { 0.0 } else { -std::f32::consts::FRAC_PI_2 };
                    chevron_clicked = ui.push_id(
                        ("nav-outline-chevron", row.path.clone()),
                        |ui| {
                            ui.put(
                                chevron_rect,
                                Image::new(texture)
                                    .fit_to_exact_size(Vec2::splat(OUTLINE_CHEVRON_W))
                                    .tint(muted)
                                    .rotate(angle, Vec2::splat(0.5))
                                    .sense(Sense::click()),
                            )
                            .clicked()
                        },
                    )
                    .inner;
                }
                if chevron_clicked {
                    if !self.outline_collapsed.remove(&row.path) {
                        self.outline_collapsed.insert(row.path.clone());
                    }
                    self.outline_selected = Some(row.path.clone());
                }
            }

            let title_x = row_rect.min.x
                + OUTLINE_ROW_PAD_X
                + OUTLINE_CHEVRON_W
                + row.depth as f32 * OUTLINE_DEPTH_STEP;
            ui.painter().text(
                Pos2::new(title_x, row_rect.center().y),
                egui::Align2::LEFT_CENTER,
                &row.title,
                egui::FontId::proportional(12.0),
                if searching && row.matches { accent } else { text_color },
            );

            if !chevron_clicked && row_response.clicked() {
                self.outline_selected = Some(row.path.clone());
                if let (Some(page), Some(reader)) = (row.page, reader.as_mut()) {
                    reader.go_to_page_with_offset(page.0 as usize, row.y);
                }
            }
            ui.advance_cursor_after_rect(row_rect);
        }

        // Arrow keys / Enter mirror old `handle_key` when the text field is not focused.
        if ui.memory(|mem| mem.focused().is_none()) {
            let current = self
                .outline_selected
                .as_ref()
                .and_then(|path| rows.iter().position(|row| &row.path == path))
                .unwrap_or(0);
            let action = ui.input_mut(|input| {
                if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                    Some("up")
                } else if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                    Some("down")
                } else if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft) {
                    Some("left")
                } else if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight) {
                    Some("right")
                } else if input.consume_key(egui::Modifiers::NONE, egui::Key::Enter) {
                    Some("enter")
                } else {
                    None
                }
            });
            match action {
                Some("up") => {
                    self.outline_selected = Some(rows[current.saturating_sub(1)].path.clone());
                }
                Some("down") => {
                    let next = (current + 1).min(rows.len() - 1);
                    self.outline_selected = Some(rows[next].path.clone());
                }
                Some("right") => {
                    let row = &rows[current];
                    if row.has_children && !row.expanded {
                        self.outline_collapsed.remove(&row.path);
                    } else if current + 1 < rows.len() {
                        self.outline_selected = Some(rows[current + 1].path.clone());
                    }
                }
                Some("left") => {
                    let row = &rows[current];
                    if row.has_children && row.expanded {
                        self.outline_collapsed.insert(row.path.clone());
                    } else if row.path.len() > 1 {
                        self.outline_selected =
                            Some(row.path[..row.path.len() - 1].to_vec());
                    }
                }
                Some("enter") => {
                    let row = &rows[current];
                    if let (Some(page), Some(reader)) = (row.page, reader.as_mut()) {
                        reader.go_to_page_with_offset(page.0 as usize, row.y);
                    }
                }
                _ => {}
            }
        }
    }

    fn bookmark_panel(
        &mut self,
        ui: &mut Ui,
        actor: &PdfiumActor,
        mut reader: Option<&mut ReaderState>,
    ) {
        let icons = self.icons.as_ref().expect("icons initialized");
        let (muted, text_color, accent) =
            nav_search_field(ui, icons, &mut self.bookmark_query, "Search Bookmark");
        let hover_color = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 46);

        let query = self.bookmark_query.to_lowercase();
        let bookmarks: Vec<_> = self
            .bookmarks
            .iter()
            .filter(|item| query.is_empty() || item.title.to_lowercase().contains(&query))
            .collect();
        if bookmarks.is_empty() {
            let message = if self.bookmarks.is_empty() {
                "No Bookmarks"
            } else {
                "No Matches"
            };
            nav_empty_state(ui, self.empty_area, message, muted);
            return;
        }

        ui.add_space(8.0);
        let list_left = ui.max_rect().min.x;
        let row_width = ui.max_rect().width();
        for bookmark in bookmarks {
            let y = ui.cursor().min.y;
            let row = Rect::from_min_size(
                Pos2::new(list_left, y),
                Vec2::new(row_width, OUTLINE_ROW_H),
            );
            let page = bookmark.page.map(|page| page.0 as usize);
            let label = format!(
                "{} — p.{}",
                bookmark.title,
                page.map(|page| page + 1).unwrap_or(0)
            );
            let response = ui.interact(
                row,
                ui.make_persistent_id(("nav-bookmark", page.unwrap_or(usize::MAX))),
                Sense::click(),
            );
            if response.hovered() {
                ui.painter().rect_filled(row, 0.0, hover_color);
            }
            ui.painter().text(
                Pos2::new(row.min.x + 8.0, row.center().y),
                egui::Align2::LEFT_CENTER,
                label,
                egui::FontId::proportional(12.0),
                text_color,
            );
            if response.clicked() {
                if let (Some(page), Some(reader)) = (page, reader.as_mut()) {
                    reader.go_to_page(page);
                }
            }
            let bookmark_title = bookmark.title.clone();
            response.context_menu(|ui| {
                let remove = ui.button("Remove Bookmark");
                if remove.clicked() {
                    if let Some(page) = page {
                        let _ = actor.toggle_user_bookmark(page, bookmark_title, 0.0);
                        self.bookmarks_loaded = false;
                        self.bookmarks_rx = None;
                    }
                    ui.close();
                }
            });
            ui.advance_cursor_after_rect(row);
        }
    }

    fn layers_panel(&mut self, ui: &mut Ui, actor: &PdfiumActor) {
        if self.layers.is_empty() {
            nav_empty_state(ui, self.empty_area, "No layers yet", ui.visuals().weak_text_color());
            return;
        }
        let dark = ui.visuals().dark_mode;
        let segmented_bg = if dark {
            Color32::from_rgb(0x32, 0x32, 0x32)
        } else {
            Color32::from_rgb(0xEF, 0xEF, 0xEF)
        };
        let text_color = if dark {
            Color32::from_rgb(0xE7, 0xE7, 0xE7)
        } else {
            Color32::from_rgb(0x1D, 0x1D, 0x1F)
        };
        let selected = self.layers.len().saturating_sub(1);
        ui.add_space(8.0);
        let list_left = ui.max_rect().min.x + 8.0;
        let row_width = (ui.max_rect().width() - 16.0).max(40.0);
        let mut changed = None;
        for (index, layer) in self.layers.iter().enumerate() {
            let y = ui.cursor().min.y;
            let row = Rect::from_min_size(
                Pos2::new(list_left, y),
                Vec2::new(row_width, 32.0),
            );
            let active = index == selected;
            let response = ui.interact(
                row,
                ui.make_persistent_id(("nav-layer", index)),
                Sense::click(),
            );
            ui.painter().rect_filled(
                row,
                6.0,
                if active { ACCENT } else { segmented_bg },
            );
            ui.painter().text(
                Pos2::new(row.min.x + 8.0, row.center().y),
                egui::Align2::LEFT_CENTER,
                if layer.visible { "◉" } else { "○" },
                egui::FontId::proportional(13.0),
                if active { Color32::WHITE } else { text_color },
            );
            ui.painter().text(
                Pos2::new(row.min.x + 8.0 + 13.0 + 8.0, row.center().y),
                egui::Align2::LEFT_CENTER,
                &layer.name,
                egui::FontId::proportional(13.0),
                if active { Color32::WHITE } else { text_color },
            );
            if response.clicked() {
                changed = Some((index, !layer.visible));
            }
            ui.advance_cursor_after_rect(Rect::from_min_size(
                Pos2::new(list_left, y),
                Vec2::new(row_width, 32.0 + 4.0),
            ));
        }
        if let Some((index, visible)) = changed {
            self.layer_toggle_rx = Some(actor.set_layer_visible(index, visible));
        }
    }

    fn annotation_panel(
        &mut self,
        ui: &mut Ui,
        actor: &PdfiumActor,
        mut reader: Option<&mut ReaderState>,
    ) {
        let icons = self.icons.clone().expect("icons initialized");
        let (muted, text_color, _accent) =
            nav_search_field(ui, &icons, &mut self.annotation_query, "Search Annotations");
        let query = self.annotation_query.trim().to_lowercase();
        let mut groups: Vec<(usize, Vec<AnnotationSnapshot>)> = Vec::new();
        for item in &self.annotations {
            if !query.is_empty() {
                let haystack = format!(
                    "{} {} {}",
                    item.title, item.contents, item.markup_text
                )
                .to_lowercase();
                if !haystack.contains(&query) {
                    continue;
                }
            }
            let page = item.page.0 as usize;
            if let Some(group) = groups.iter_mut().find(|(index, _)| *index == page) {
                group.1.push(item.clone());
            } else {
                groups.push((page, vec![item.clone()]));
            }
        }

        if groups.is_empty() {
            nav_empty_state(
                ui,
                self.empty_area,
                if self.annotation_query.trim().is_empty() {
                    "No Annotations"
                } else {
                    "No Matches"
                },
                muted,
            );
            self.draw_annotation_export(ui, &icons, muted);
            return;
        }

        let dark = ui.visuals().dark_mode;
        let border = if dark {
            Color32::from_rgb(0x43, 0x43, 0x43)
        } else {
            Color32::from_rgb(0xC9, 0xCD, 0xD4)
        };
        let annot_hover = if dark {
            Color32::from_rgb(0x54, 0x4B, 0x31)
        } else {
            Color32::from_rgb(0xFF, 0xF7, 0xCD)
        };
        let selected_fill = annot_hover;
        let selected_border = if dark {
            Color32::from_rgb(0xCC, 0x97, 0x00)
        } else {
            Color32::from_rgb(0xFF, 0xE1, 0x69)
        };
        ui.add_space(8.0);
        let list_left = ui.max_rect().min.x + 10.0;
        let row_width = (ui.max_rect().width() - 20.0).max(40.0);

        for (page, annots) in groups {
            let expanded = !self.annotation_expanded.contains(&page);
            let y = ui.cursor().min.y;
            let header = Rect::from_min_size(
                Pos2::new(list_left, y),
                Vec2::new(row_width, 36.0),
            );
            if ui
                .interact(
                    header,
                    ui.make_persistent_id(("nav-annot-header", page)),
                    Sense::click(),
                )
                .clicked()
            {
                if !self.annotation_expanded.remove(&page) {
                    self.annotation_expanded.insert(page);
                }
            }
            ui.painter().text(
                Pos2::new(header.min.x + 10.0, header.center().y),
                egui::Align2::LEFT_CENTER,
                format!("Page {}", page + 1),
                egui::FontId::proportional(12.0),
                text_color,
            );
            ui.painter().text(
                Pos2::new(header.max.x - 30.0, header.center().y),
                egui::Align2::RIGHT_CENTER,
                annots.len().to_string(),
                egui::FontId::proportional(11.0),
                text_color,
            );
            if let Some(texture) = icons.annot.get("chevron") {
                ui.put(
                    Rect::from_center_size(
                        Pos2::new(header.max.x - 12.0, header.center().y),
                        Vec2::splat(14.0),
                    ),
                    Image::new(texture)
                        .fit_to_exact_size(Vec2::splat(14.0))
                        .tint(text_color)
                        .rotate(
                            if expanded { 0.0 } else { -std::f32::consts::FRAC_PI_2 },
                            Vec2::splat(0.5),
                        ),
                );
            }
            ui.painter().line_segment(
                [
                    Pos2::new(header.min.x, header.max.y),
                    Pos2::new(header.max.x, header.max.y),
                ],
                egui::Stroke::new(0.5, border),
            );
            ui.advance_cursor_after_rect(header);
            if !expanded {
                continue;
            }

            for item in annots {
                let key = (page, item.index);
                let selected = self.annotation_selected == Some(key);
                let has_preview = matches!(
                    item.subtype,
                    AnnotationSubtype::Ink
                        | AnnotationSubtype::Stamp
                        | AnnotationSubtype::Line
                        | AnnotationSubtype::Square
                        | AnnotationSubtype::Circle
                        | AnnotationSubtype::Polygon
                        | AnnotationSubtype::PolyLine
                );
                let row_height = if has_preview { 190.0 } else { 96.0 };
                let y = ui.cursor().min.y;
                let row = Rect::from_min_size(
                    Pos2::new(list_left, y),
                    Vec2::new(row_width, row_height),
                );
                let response = ui.interact(
                    row,
                    ui.make_persistent_id(("nav-annotation", key)),
                    Sense::click(),
                );
                let inner = row.shrink2(Vec2::new(0.0, 3.0));
                ui.painter().rect_filled(
                    inner,
                    6.0,
                    if selected {
                        selected_fill
                    } else if response.hovered() {
                        annot_hover
                    } else {
                        Color32::TRANSPARENT
                    },
                );
                if selected {
                    ui.painter().rect_stroke(
                        inner,
                        6.0,
                        egui::Stroke::new(1.0, selected_border),
                        egui::StrokeKind::Outside,
                    );
                }
                let icon_name = annot_icon_name(item.subtype);
                if let Some(texture) = icons.annot.get(icon_name) {
                    ui.painter().image(
                        texture.id(),
                        Rect::from_center_size(
                            Pos2::new(inner.min.x + 15.0, inner.min.y + 20.0),
                            Vec2::splat(18.0),
                        ),
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        text_color,
                    );
                }
                ui.painter().text(
                    Pos2::new(inner.min.x + 30.0, inner.min.y + 20.0),
                    egui::Align2::LEFT_CENTER,
                    &item.title,
                    egui::FontId::proportional(12.0),
                    text_color,
                );
                ui.painter().text(
                    Pos2::new(inner.max.x - 8.0, inner.min.y + 20.0),
                    egui::Align2::RIGHT_CENTER,
                    formatted_date(&item.pdf_date),
                    egui::FontId::proportional(11.0),
                    text_color,
                );
                if !item.markup_text.is_empty() {
                    ui.painter().rect_filled(
                        Rect::from_min_size(
                            Pos2::new(inner.min.x + 14.0, inner.min.y + 38.0),
                            Vec2::new(4.0, 16.0),
                        ),
                        0.0,
                        Color32::from_rgb(
                            (item.color.0 * 255.0) as u8,
                            (item.color.1 * 255.0) as u8,
                            (item.color.2 * 255.0) as u8,
                        ),
                    );
                    ui.scope_builder(
                        UiBuilder::new().max_rect(Rect::from_min_max(
                            Pos2::new(inner.min.x + 28.0, inner.min.y + 36.0),
                            Pos2::new(inner.max.x - 8.0, inner.min.y + 60.0),
                        )),
                        |ui| {
                            ui.label(
                                egui::RichText::new(&item.markup_text)
                                    .size(12.0)
                                    .color(text_color),
                            );
                        },
                    );
                }
                if !item.contents.is_empty() {
                    ui.scope_builder(
                        UiBuilder::new().max_rect(Rect::from_min_max(
                            Pos2::new(inner.min.x + 10.0, inner.min.y + 64.0),
                            Pos2::new(inner.max.x - 10.0, inner.max.y - 6.0),
                        )),
                        |ui| {
                            ui.label(
                                egui::RichText::new(&item.contents)
                                    .size(12.0)
                                    .color(text_color),
                            );
                        },
                    );
                }
                if response.clicked() {
                    self.annotation_selected = Some(key);
                    if let Some(reader) = reader.as_mut() {
                        reader.go_to_page(page);
                    }
                    self.annotation_panel_request = Some((
                        page,
                        item.index,
                        item.contents.clone(),
                        Color32::from_rgb(
                            (item.color.0 * 255.0) as u8,
                            (item.color.1 * 255.0) as u8,
                            (item.color.2 * 255.0) as u8,
                        ),
                        match item.subtype {
                            AnnotationSubtype::Highlight
                            | AnnotationSubtype::Underline
                            | AnnotationSubtype::Squiggly
                            | AnnotationSubtype::Strikeout => {
                                crate::overlays::AnnotationPanelStyle::Markup
                            }
                            AnnotationSubtype::Text => crate::overlays::AnnotationPanelStyle::Note,
                            _ => crate::overlays::AnnotationPanelStyle::None,
                        },
                    ));
                }
                let annot_page = PageId(page as u32);
                let annot_index = item.index;
                response.context_menu(|ui| {
                    let delete = ui.button("Delete Annotation");
                    if delete.clicked() {
                        if let Some(reader) = reader.as_mut() {
                            reader.enqueue_edit(EditRequest::RemoveAnnotation {
                                page: annot_page,
                                index: annot_index,
                            });
                        }
                        ui.close();
                    }
                    ui.separator();
                    ui.label("Color");
                    ui.horizontal_wrapped(|ui| {
                        for color in ANNOT_COLORS {
                            let rgb = Color32::from_rgb(
                                (color.0 * 255.0) as u8,
                                (color.1 * 255.0) as u8,
                                (color.2 * 255.0) as u8,
                            );
                            let swatch = ui.add(
                                egui::Button::new("  ")
                                    .fill(rgb)
                                    .corner_radius(8.0)
                                    .min_size(Vec2::splat(20.0)),
                            );
                            if swatch.clicked() {
                                self.annotation_color_rx = Some((
                                    actor.annotation_state_at(annot_page, annot_index),
                                    annot_page,
                                    annot_index,
                                    color,
                                ));
                                ui.close();
                            }
                        }
                    });
                });
                ui.advance_cursor_after_rect(row);
            }
        }
        self.draw_annotation_export(ui, &icons, muted);
    }

    fn draw_annotation_export(&mut self, ui: &mut Ui, icons: &IconSet, muted: Color32) {
        let dark = ui.visuals().dark_mode;
        let border = if dark {
            Color32::from_rgb(0x43, 0x43, 0x43)
        } else {
            Color32::from_rgb(0xC9, 0xCD, 0xD4)
        };
        let surface = if dark {
            Color32::from_rgb(0x2E, 0x2E, 0x2E)
        } else {
            Color32::WHITE
        };
        let hover = if dark {
            Color32::from_rgb(0x54, 0x4B, 0x31)
        } else {
            Color32::from_rgb(0xFF, 0xF7, 0xCD)
        };
        let text_color = if dark {
            Color32::from_rgb(0xE7, 0xE7, 0xE7)
        } else {
            Color32::from_rgb(0x1D, 0x1D, 0x1F)
        };
        let panel = ui.max_rect();
        let button = Rect::from_min_size(
            Pos2::new(panel.max.x - 36.0, panel.max.y - 36.0),
            Vec2::splat(26.0),
        );
        let response = ui.interact(
            button,
            ui.make_persistent_id("nav-annotation-export"),
            Sense::click(),
        );
        if response.hovered() {
            ui.painter().rect_filled(button, 6.0, hover);
        }
        if let Some(texture) = icons.annot.get("export") {
            ui.painter().image(
                texture.id(),
                Rect::from_center_size(button.center(), Vec2::splat(18.0)),
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                muted,
            );
        }
        if response.clicked() {
            self.annotation_export_open = !self.annotation_export_open;
        }
        if !self.annotation_export_open {
            return;
        }
        let menu = Rect::from_min_size(
            Pos2::new(panel.max.x - 160.0, panel.max.y - 30.0 - 4.0 * 26.0),
            Vec2::new(150.0, 4.0 * 26.0),
        );
        ui.painter().rect_filled(menu, 6.0, surface);
        ui.painter().rect_stroke(
            menu,
            6.0,
            egui::Stroke::new(1.0, border),
            egui::StrokeKind::Outside,
        );
        ui.painter().text(
            Pos2::new(menu.min.x + 10.0, menu.min.y + 13.0),
            egui::Align2::LEFT_CENTER,
            "Export Annotations as…",
            egui::FontId::proportional(12.0),
            muted,
        );
        for (index, (label, extension)) in [
            ("Text", "txt"),
            ("HTML", "html"),
            ("Markdown", "md"),
        ]
        .into_iter()
        .enumerate()
        {
            let item = Rect::from_min_size(
                Pos2::new(menu.min.x, menu.min.y + 26.0 * (index as f32 + 1.0)),
                Vec2::new(150.0, 26.0),
            );
            let item_response = ui.interact(
                item,
                ui.make_persistent_id(("nav-annotation-export-item", extension)),
                Sense::click(),
            );
            if item_response.hovered() {
                ui.painter().rect_filled(item, 0.0, hover);
            }
            ui.painter().text(
                Pos2::new(item.min.x + 10.0, item.center().y),
                egui::Align2::LEFT_CENTER,
                label,
                egui::FontId::proportional(12.0),
                text_color,
            );
            if item_response.clicked() {
                self.annotation_export_open = false;
                export_annotations(extension, &self.annotations);
            }
        }
    }

    fn search_panel(
        &mut self,
        ui: &mut Ui,
        _actor: &PdfiumActor,
        mut reader: Option<&mut ReaderState>,
    ) {
        let icons = self.icons.as_ref().expect("icons initialized");
        let (muted, text_color, accent) = nav_search_field(ui, icons, &mut self.search_query, "Search");
        if self.search_query != self.search_last_query {
            self.search_debounce_until = Some(Instant::now() + Duration::from_millis(500));
        }

        if self.hits.is_empty() {
            nav_empty_state(ui, self.empty_area, "No Results Found", muted);
            return;
        }

        let surface = if ui.visuals().dark_mode {
            Color32::from_rgb(0x2E, 0x2E, 0x2E)
        } else {
            Color32::WHITE
        };
        let hover_color = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 46);
        ui.add_space(20.0);
        let list_left = ui.max_rect().min.x + 10.0;
        let row_width = (ui.max_rect().width() - 20.0).max(40.0);
        for (index, hit) in self.hits.iter().enumerate() {
            let y = ui.cursor().min.y;
            let row = Rect::from_min_size(
                Pos2::new(list_left, y),
                Vec2::new(row_width, 34.0),
            );
            let response = ui.interact(
                row,
                ui.make_persistent_id(("nav-search", index, hit.page.0, hit.start)),
                Sense::click(),
            );
            ui.painter().rect_filled(
                row,
                4.0,
                if response.hovered() { hover_color } else { surface },
            );
            let label = format!(
                "p.{} {}",
                hit.page.0 + 1,
                hit.snippet.replace('\n', " ")
            );
            ui.scope_builder(
                UiBuilder::new().max_rect(Rect::from_min_max(
                    Pos2::new(row.min.x + 10.0, row.min.y + 6.0),
                    Pos2::new(row.max.x - 10.0, row.max.y - 6.0),
                )),
                |ui| {
                    ui.label(egui::RichText::new(label).size(12.0).color(text_color));
                },
            );
            if response.clicked() {
                if let Some(reader) = reader.as_mut() {
                    reader.focus_search_hit(hit.page.0 as usize, hit.rect);
                }
            }
            ui.advance_cursor_after_rect(Rect::from_min_size(
                Pos2::new(list_left, y),
                Vec2::new(row_width, 38.0),
            ));
        }
    }
}

fn nav_empty_state(ui: &mut Ui, area: Rect, message: &str, color: Color32) {
    let center = area.center();
    ui.painter().text(
        center,
        egui::Align2::CENTER_CENTER,
        message,
        egui::FontId::proportional(15.0),
        color,
    );
    ui.advance_cursor_after_rect(Rect::from_min_max(
        Pos2::new(area.min.x, center.y - 8.0),
        Pos2::new(area.max.x, center.y + 8.0),
    ));
}

fn nav_search_field(
    ui: &mut Ui,
    icons: &IconSet,
    query: &mut String,
    placeholder: &str,
) -> (Color32, Color32, Color32) {
    let dark = ui.visuals().dark_mode;
    let (field_bg, field_border, field_icon, muted, text_color, accent) = if dark {
        (
            Color32::from_rgb(0x20, 0x23, 0x23),
            Color32::from_rgb(0x3C, 0x42, 0x42),
            Color32::from_rgb(0x9B, 0x9C, 0x9C),
            Color32::from_rgb(0x8F, 0x91, 0x91),
            Color32::from_rgb(0xE7, 0xE7, 0xE7),
            Color32::from_rgb(0x0A, 0x84, 0xFF),
        )
    } else {
        (
            Color32::from_rgb(0xF2, 0xF2, 0xF7),
            Color32::from_rgb(0xD6, 0xD6, 0xD8),
            Color32::from_rgb(0x8E, 0x8E, 0x93),
            Color32::from_rgb(0x8E, 0x8E, 0x93),
            Color32::from_rgb(0x1D, 0x1D, 0x1F),
            Color32::from_rgb(0x00, 0x7A, 0xFF),
        )
    };
    let field_rect = Rect::from_min_size(
        Pos2::new(
            ui.cursor().min.x + OUTLINE_LIST_PAD_X,
            ui.cursor().min.y + OUTLINE_LIST_PAD_X,
        ),
        Vec2::new(
            (ui.available_width() - 2.0 * OUTLINE_LIST_PAD_X).max(40.0),
            OUTLINE_SEARCH_H,
        ),
    );
    ui.painter()
        .rect_filled(field_rect, OUTLINE_SEARCH_RADIUS, field_bg);
    ui.painter().rect_stroke(
        field_rect,
        OUTLINE_SEARCH_RADIUS,
        egui::Stroke::new(1.0, field_border),
        egui::StrokeKind::Outside,
    );
    if let Some(texture) = icons.textures.get(&Icon::Search) {
        ui.painter().image(
            texture.id(),
            Rect::from_center_size(
                Pos2::new(field_rect.min.x + 12.0 + 8.0, field_rect.center().y),
                Vec2::splat(16.0),
            ),
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            field_icon,
        );
    }
    let text_rect = Rect::from_min_max(
        Pos2::new(field_rect.min.x + 12.0 + 16.0 + 6.0, field_rect.min.y + 3.0),
        Pos2::new(field_rect.max.x - 12.0, field_rect.max.y - 3.0),
    );
    ui.scope_builder(UiBuilder::new().max_rect(text_rect), |ui| {
        ui.add(
            egui::TextEdit::singleline(query)
                .frame(egui::Frame::new())
                .align(egui::Align2::LEFT_CENTER)
                .hint_text(placeholder)
                .desired_width(text_rect.width()),
        );
    });
    ui.advance_cursor_after_rect(Rect::from_min_size(
        field_rect.min,
        Vec2::new(field_rect.width(), field_rect.height() + OUTLINE_LIST_PAD_X),
    ));
    (muted, text_color, accent)
}

fn annot_icon_name(subtype: AnnotationSubtype) -> &'static str {
    match subtype {
        AnnotationSubtype::Highlight => "highlight",
        AnnotationSubtype::Underline => "underline",
        AnnotationSubtype::Squiggly => "squiggly",
        AnnotationSubtype::Strikeout => "strikeout",
        _ => "note",
    }
}

fn formatted_date(raw: &str) -> String {
    let digits: String = raw.chars().filter(|ch| ch.is_ascii_digit()).collect();
    if digits.len() < 14 {
        return String::new();
    }
    format!("{}/{}/{}", &digits[0..4], &digits[4..6], &digits[6..8])
}

fn export_annotations(extension: &str, items: &[AnnotationSnapshot]) {
    if items.is_empty() {
        return;
    }
    let mut groups: Vec<(usize, Vec<&AnnotationSnapshot>)> = Vec::new();
    for item in items {
        let page = item.page.0 as usize;
        if let Some(group) = groups.iter_mut().find(|(index, _)| *index == page) {
            group.1.push(item);
        } else {
            groups.push((page, vec![item]));
        }
    }
    let mut text = String::new();
    for (page, annots) in groups {
        match extension {
            "html" => text.push_str(&format!("<h2>Page {}</h2>\n", page + 1)),
            "md" => text.push_str(&format!("## Page {}\n", page + 1)),
            _ => text.push_str(&format!("Page {}\n", page + 1)),
        }
        for item in annots {
            let line = match extension {
                "html" => format!(
                    "<p><strong>{}</strong> – {}</p>\n",
                    item.title,
                    formatted_date(&item.pdf_date)
                ),
                "md" => format!(
                    "- **{}** — {} ({})\n",
                    item.title,
                    item.contents,
                    formatted_date(&item.pdf_date)
                ),
                _ => format!(
                    "[{}] {}  {}\n",
                    annot_icon_name(item.subtype),
                    item.title,
                    formatted_date(&item.pdf_date)
                ),
            };
            text.push_str(&line);
            if !item.markup_text.is_empty() {
                text.push_str(&format!("  Quoted: {}\n", item.markup_text));
            }
        }
        text.push('\n');
    }
    let filename = format!("Annotations.{}", extension);
    if let Some(path) = rfd::FileDialog::new().set_file_name(&filename).save_file() {
        let _ = std::fs::write(path, text);
    }
}

fn panel_label(panel: NavPanel) -> &'static str {
    match panel {
        NavPanel::Thumbnail => "Thumbnail",
        NavPanel::Outline => "Outline",
        NavPanel::Bookmark => "Bookmark",
        NavPanel::Layers => "Layers",
        NavPanel::Annotations => "Annotations",
        NavPanel::Search => "Search",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_buttons_share_library_top_inset() {
        let ctx = Context::default();
        let icons = IconSet::new(&ctx);
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(316.0, crate::theme::TITLEBAR_HEIGHT),
            )),
            ..Default::default()
        };
        let header_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(316.0, HEADER_HEIGHT));
        let mut output = ctx.run_ui(raw, |ui| {
            let _ = NavigationState::header_buttons_ui(ui, header_rect, &icons);
            let expected_cursor = HEADER_HEIGHT + ui.spacing().item_spacing.y;
            assert!(
                (ui.cursor().min.y - expected_cursor).abs() < 0.01,
                "sidebar header should reserve full header height"
            );
        });
        let icon_rects: Vec<Rect> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(r)
                    if r.rect.size() == Vec2::splat(TOOLBAR_ICON_SIZE)
                        && r.fill != egui::Color32::TRANSPARENT =>
                {
                    Some(r.rect)
                }
                _ => None,
            })
            .collect();
        assert_eq!(icon_rects.len(), 2, "expected AI and Sidebar icons");
        for rect in icon_rects {
            assert!(
                (rect.min.y - TOOLBAR_ICON_TOP_INSET).abs() < 0.01,
                "sidebar header icon not aligned with Library toolbar: {rect:?}"
            );
        }
        output.textures_delta.clear();
    }

    #[test]
    fn header_sidebar_button_requests_collapse() {
        let ctx = Context::default();
        let icons = IconSet::new(&ctx);
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(316.0, crate::theme::TITLEBAR_HEIGHT),
            )),
            ..Default::default()
        };
        let header_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(316.0, HEADER_HEIGHT));
        let mut output = ctx.run_ui(raw.clone(), |ui| {
            let _ = NavigationState::header_buttons_ui(ui, header_rect, &icons);
        });
        output.textures_delta.clear();
        let pos = Pos2::new(255.0, 22.0);
        let mut click = raw;
        click.events.push(egui::Event::PointerMoved(pos));
        click.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        click.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        let mut output = ctx.run_ui(click, |ui| {
            let (_, collapse) = NavigationState::header_buttons_ui(ui, header_rect, &icons);
            assert!(collapse, "sidebar header button should request collapse");
        });
        output.textures_delta.clear();
    }
}

pub(crate) fn raster_image(raster: &Raster) -> ColorImage {
    let stride = raster.stride.unsigned_abs() as usize;
    let row = raster.width * 4;
    let mut pixels = Vec::with_capacity(raster.width * raster.height);
    for y in 0..raster.height {
        let start = y * stride;
        let end = (start + row).min(raster.pixels.len());
        // PDFium renders into FPDFBitmap_BGRA; egui ColorImage expects RGBA.
        for bgra in raster.pixels[start..end].chunks_exact(4) {
            pixels.push(Color32::from_rgba_unmultiplied(
                bgra[2], bgra[1], bgra[0], bgra[3],
            ));
        }
    }
    ColorImage::new([raster.width, raster.height], pixels)
}
