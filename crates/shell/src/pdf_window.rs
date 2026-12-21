//! GPUI window for viewing a PDF document.
//!
//! First migration slice: the three-pane workspace shell. Sidebar and
//! inspector are structural placeholders; the center pane hosts the reader.

mod annotation_panel;
mod history;
mod navigation_history;
mod image_edit;
mod inspector_panel;
mod signature;
mod text_format_panel;
mod tools;
mod vector_edit;
mod watermark;

use self::watermark::WatermarkWorkspaceState;

use arc_pdf_model::{
    AnnotationEdit, AnnotationKind, AnnotationState, GlyphInfo, MarkupStyle, MarkupSubtype,
    PageSelection, Rect, SemanticTextSource, Vec2,
};

use crate::style::{
    floating_panel, floating_panel_header, floating_panel_hint, floating_panel_value, menu_surface,
    small_shadow, toolbar_icon_button, toolbar_toggle_button, TitleBarExt, HEADER_CONTENT_INSET,
    PDF_AI_SVG, PDF_CHEVRON_SVG, PDF_EDIT_SVG, PDF_FILLSIGN_SVG, PDF_HOME_SVG, PDF_MARKUP_SVG,
    PDF_PAGES_SVG, PDF_SHARE_SVG, PDF_SIDEBAR_SVG, PDF_TOOLS_SVG, TOOLBAR_HEIGHT, TRAFFIC_LIGHTS_W,
};

// Mirrors PDFWorkspaceSplitViewController split items (Swift baseline).
const PDF_SIDEBAR_MIN: Pixels = px(250.);
const PDF_SIDEBAR_MAX: Pixels = px(400.);
const PDF_INSPECTOR_MIN: Pixels = px(250.);
const PDF_INSPECTOR_MAX: Pixels = px(400.);
const PDF_CENTER_MIN: Pixels = px(400.);

// PagesViewController geometry and PagesTransitionCoordinator timings.
const PAGES_COLUMNS: usize = 6;
const PAGES_GAP: Pixels = px(20.);
const PAGES_INSET_X: Pixels = px(40.);
const PAGES_INSET_Y: Pixels = px(20.);
const PAGES_LABEL_HEIGHT: Pixels = px(30.);

// PagesToolbarController: BaseToolbarController's floating pill.
const PAGES_TOOLBAR_PILL_HEIGHT: Pixels = px(42.);
const PAGES_TOOLBAR_TOP_MARGIN: Pixels = px(10.);
const PAGES_TOOLBAR_SIDE_MARGIN: Pixels = px(2.);
const PAGES_TOOLBAR_MIN_SIDE_MARGIN: f32 = 12.;
const PAGES_TOOLBAR_STACK_GAP: f32 = 8.;
const PAGES_TOOLBAR_PILL_INSET: Pixels = px(8.);
const PAGES_TOOLBAR_BUTTON_ICON: Pixels = px(22.);
const PAGES_TOOLBAR_WASH_HEIGHT: Pixels = px(26.);
const PAGES_TOOLBAR_WASH_RADIUS: Pixels = px(6.);
const PAGES_TOOLBAR_LABEL_SIZE: Pixels = px(13.);
const PAGES_TOOLBAR_MORE_WIDTH: f32 = 28.;
const PAGES_TOOLBAR_MORE_HEIGHT: f32 = 26.;
const PAGES_TOOLBAR_MORE_ICON: Pixels = px(13.);
const PAGES_TOOLBAR_HOVER_BG: Hsla = hsla(0., 0., 0.667, 0.2);
const PAGES_TOOLBAR_CLEAR_BG: Hsla = hsla(0., 0., 0., 0.);

// PagesViewController.view.layer.backgroundColor = ThemeColor.primaryColor.
// Shared by the grid and the titlebar so pages mode reads as one surface.
fn pages_background(dark: bool) -> Rgba {
    if dark {
        rgb(0x1C1C1E)
    } else {
        rgb(0xF7F7F7)
    }
}

const PAGES_INSERT_SVG: &[u8] = include_bytes!("../../../assets/svg/pages_insert.svg");
const PAGES_APPEND_SVG: &[u8] = include_bytes!("../../../assets/svg/pages_append.svg");
const PAGES_ROTATE_SVG: &[u8] = include_bytes!("../../../assets/svg/pages_rotate.svg");
const PAGES_COPY_SVG: &[u8] = include_bytes!("../../../assets/svg/pages_copy.svg");
const PAGES_PASTE_SVG: &[u8] = include_bytes!("../../../assets/svg/pages_paste.svg");
const PAGES_EXTRACT_SVG: &[u8] = include_bytes!("../../../assets/svg/pages_extract.svg");
const PAGES_DELETE_SVG: &[u8] = include_bytes!("../../../assets/svg/pages_delete.svg");
const PAGES_EXIT_SVG: &[u8] = include_bytes!("../../../assets/svg/pages_exit.svg");
const PAGES_MORE_SVG: &[u8] = include_bytes!("../../../assets/svg/chevron_forward_2.svg");
const ANNOT_HIGHLIGHT_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_highlight.svg");
const ANNOT_UNDERLINE_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_underline.svg");
const ANNOT_SQUIGGLY_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_squiggly.svg");
const ANNOT_STRIKEOUT_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_strikeout.svg");
const ANNOT_NOTE_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_note.svg");
const ANNOT_LOOKUP_SVG: &[u8] = include_bytes!("../../../assets/svg/lookup.svg");
const ANNOT_TRANSLATE_SVG: &[u8] = include_bytes!("../../../assets/svg/translate.svg");
const ANNOT_COLOR_WHEEL_SVG: &[u8] = include_bytes!("../../../assets/svg/color_wheel.svg");
const ANNOT_COLOR_ARROW_SVG: &[u8] = br#"
<svg width="22" height="22" viewBox="0 0 22 22" fill="none" xmlns="http://www.w3.org/2000/svg">
<path d="M7.5 10L11 13.5L14.5 10" stroke="white" stroke-opacity="0.8" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"#;
const ANNOT_BORDER_SVG: &[u8] = include_bytes!("../../../assets/svg/panel_border.svg");
const ANNOT_FILL_SVG: &[u8] = include_bytes!("../../../assets/svg/panel_fill.svg");
const ANNOT_THICKNESS_SVG: &[u8] = include_bytes!("../../../assets/svg/shape_thickness.svg");
const ANNOT_DELETE_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_delete.svg");

const PAGES_ASPECT: f32 = 1.414;
const PAGES_FLIGHT_DURATION: Duration = Duration::from_millis(300);
const PAGES_CROSSFADE_DURATION: Duration = Duration::from_millis(80);
const PAGES_BACKGROUND_FADE_DURATION: Duration = Duration::from_millis(150);
/// Near-critically damped spring for collection-view reorder shifts.
const PAGES_REORDER_SPRING: SpringConfig = SpringConfig::new(420.0, 42.0, 1.0);

// Mirrors macOS `PDFPageNumberView`: 80x40 at the bottom-right with 8pt
// corners, then the same 0.2s fade-in / 1.5s hold / 0.3s fade-out timing.
const PAGE_INDICATOR_WIDTH: Pixels = px(80.);
const PAGE_INDICATOR_HEIGHT: Pixels = px(40.);
const PAGE_INDICATOR_INSET_X: Pixels = px(50.);
const PAGE_INDICATOR_INSET_Y: Pixels = px(30.);
const PAGE_INDICATOR_RADIUS: Pixels = px(8.);
const PAGE_INDICATOR_HOLD: Duration = Duration::from_millis(1500);
const PAGE_INDICATOR_FADE_IN: Duration = Duration::from_millis(200);
const PAGE_INDICATOR_FADE_OUT: Duration = Duration::from_millis(300);

// Mirrors macOS `BookmarkCornerView`: enlarged from the original 24pt icon to
// 30pt, 6pt from the page's right edge, revealed by a 56pt hover hot zone or
// the Bookmark sidebar tab.
const BOOKMARK_SVG: &[u8] = include_bytes!("../../../assets/svg/nav_bookmark.svg");
const BOOKMARK_FILL_SVG: &[u8] = br#"
<svg width="20" height="20" viewBox="0 0 20 20" fill="none" xmlns="http://www.w3.org/2000/svg">
<path d="M5 4C5 3 5.5 2.5 6.5 2.5H13.5C14.5 2.5 15 3 15 4V17.5L10 13.6L5 17.5V4Z" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor" fill="currentColor"/>
</svg>"#;
const BOOKMARK_CORNER_SIZE: Pixels = px(30.);
const BOOKMARK_CORNER_INSET: Pixels = px(6.);
const BOOKMARK_HOT_ZONE: Pixels = px(56.);
const BOOKMARK_FADE_IN: Duration = Duration::from_millis(180);
const BOOKMARK_FADE_OUT: Duration = Duration::from_millis(150);

/// Thumbnail that follows the pointer during a Pages reorder drag. GPUI paints
/// the active drag view above every deferred layer, so this stays above the
/// grid while the grid itself previews the reordered positions.
struct PagesDragPreview {
    image: Option<Arc<RenderImage>>,
    width: Pixels,
    height: Pixels,
}

impl Render for PagesDragPreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(self.width)
            .h(self.height)
            .rounded(px(6.))
            .shadow(small_shadow())
            .child(if let Some(image) = self.image.clone() {
                img(ImageSource::Render(image))
                    .w_full()
                    .h_full()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            } else {
                div().into_any_element()
            })
    }
}

/// Transient page-indicator timing, mirroring macOS `PDFPageNumberView`:
/// scrolling extends the hold without restarting an in-progress fade-in.
struct PageIndicatorState {
    last_activity: Option<Instant>,
    alpha: f32,
    alpha_at: Instant,
}

impl Default for PageIndicatorState {
    fn default() -> Self {
        Self {
            last_activity: None,
            alpha: 0.,
            alpha_at: Instant::now(),
        }
    }
}

impl PageIndicatorState {
    fn show(&mut self) {
        self.last_activity = Some(Instant::now());
    }

    /// Advance the fade and keep requesting frames through the hold so the
    /// fade-out starts on time even when no further scroll events arrive.
    fn opacity(&mut self, window: &mut Window) -> f32 {
        let now = Instant::now();
        let holding = self
            .last_activity
            .is_some_and(|t| now.duration_since(t) < PAGE_INDICATOR_HOLD);
        let target = if holding { 1. } else { 0. };
        if target > self.alpha {
            let step = now.duration_since(self.alpha_at).as_secs_f32()
                / PAGE_INDICATOR_FADE_IN.as_secs_f32();
            self.alpha = (self.alpha + step).min(1.);
        } else if target < self.alpha {
            let step = now.duration_since(self.alpha_at).as_secs_f32()
                / PAGE_INDICATOR_FADE_OUT.as_secs_f32();
            self.alpha = (self.alpha - step).max(0.);
        }
        self.alpha_at = now;
        if holding || self.alpha != target {
            window.request_animation_frame();
        }
        self.alpha
    }
}

/// Fade state for the PageView-style bookmark corner.
struct BookmarkCornerState {
    alpha: f32,
    alpha_at: Instant,
}

impl Default for BookmarkCornerState {
    fn default() -> Self {
        Self {
            alpha: 0.,
            alpha_at: Instant::now(),
        }
    }
}

impl BookmarkCornerState {
    fn opacity(&mut self, visible: bool, window: &mut Window) -> f32 {
        let now = Instant::now();
        let target = if visible { 1. } else { 0. };
        if target > self.alpha {
            let step =
                now.duration_since(self.alpha_at).as_secs_f32() / BOOKMARK_FADE_IN.as_secs_f32();
            self.alpha = (self.alpha + step).min(1.);
        } else if target < self.alpha {
            let step =
                now.duration_since(self.alpha_at).as_secs_f32() / BOOKMARK_FADE_OUT.as_secs_f32();
            self.alpha = (self.alpha - step).max(0.);
        }
        self.alpha_at = now;
        if self.alpha != target {
            window.request_animation_frame();
        }
        self.alpha
    }
}

use self::annotation_panel::AnnotationPanelState;
use self::text_format_panel::TextFormatState;
use crate::chrome::observe_frame;
use crate::edit_toolbar::{EditTool, EditToolSelected, EditToolbar};
use crate::fillsign_toolbar::{FillSignToolSelected, FillSignToolbar};
use crate::i18n::tr;
use crate::markup_toolbar::{
    MarkupColorChanged, MarkupOpacityChanged, MarkupShapeChanged, MarkupStampSelected,
    MarkupStrokeChanged, MarkupTool, MarkupToolSelected, MarkupToolbar,
};
use crate::text_markup_panel::{
    LookupRequested, MarkupRequested, TextMarkupPanel, TranslateRequested,
};
use crate::tooltip::{TipExt, TipSide};
use crate::window_state::WindowFrameKey;
use arc_pdf_canvas::{
    AnnotationEdited, AnnotationPanelRequested, AnnotationSelected, EditActionRequested, EditPhase,
    FillSignActionRequested, InkDragCommitted, LinkActivated, PageFlightSource, PageIndicatorRequested,
    PageResourcesReleased, PdfView, SelectionChanged, SelectionCommitted, ToolKind, WorkMode,
};
use arc_pdf_engine::{LinkTarget, ObjectMatrix, PageElementKind, ParagraphSnapshot};
use arc_pdf_navigation::{
    NavigationEvent, NavigationPanel, NavigationPanelChanged, NavigationPanelState,
};
use arc_pdf_worker::PdfiumActor;
use gpui::prelude::*;
use gpui::*;
use std::collections::HashMap;
use std::future::Future;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

// Global actions for the PDF window. Registered by the root app so Save and
// tool changes work anywhere in the window, matching Swift's command menu.
actions!(
    pdf,
    [
        Save,
        ReadTool,
        EditMode,
        TextTool,
        PagesView,
        CancelTool,
        Undo,
        Redo,
        MarkupHighlight,
        MarkupUnderline,
        MarkupStrikeout,
        MarkupNote,
    ]
);

/// Mirrors macOS `PDFSidebarMode` (PDFSidebarPanelController.swift:14-17).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SidebarMode {
    Navigation,
    AiChat,
}

/// Which divider is currently being dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaneDrag {
    Sidebar,
    Inspector,
}

impl PaneDrag {
    fn id(self) -> &'static str {
        match self {
            Self::Sidebar => "pdf-sidebar-resize",
            Self::Inspector => "pdf-inspector-resize",
        }
    }
}

/// Save status surfaced in the toolbar. `Saved` carries the number of sessions
/// committed as part of the atomic write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveStatus {
    Idle,
    Saving,
    Saved(usize),
    Failed(String),
}

/// Uncommitted Fill & Sign content. Kept out of the PDF until Enter, matching
/// macOS's `FillSignCreateTool` draft stage.
#[derive(Clone, Debug)]
struct FillSignDraft {
    tool: arc_pdf_model::FillSignTool,
    page: arc_pdf_model::PageId,
    rect: Rect,
    text: String,
}

/// Focused AcroForm widget. `point` is page-view space and is passed through
/// the Swift `setTextFieldValue` bridge on every committed value.
#[derive(Clone, Debug)]
struct FormFieldFocus {
    page: arc_pdf_model::PageId,
    point: Vec2,
    value: String,
    rect: Rect,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PagesTransitionKind {
    Show,
    Dismiss,
}

struct PagesFlight {
    index: usize,
    image: Arc<gpui::RenderImage>,
    from: Bounds<Pixels>,
    to: Bounds<Pixels>,
}

struct PagesTransition {
    token: u64,
    kind: PagesTransitionKind,
    flights: Vec<PagesFlight>,
    duration: Duration,
}

/// One `PagesToolbarController` action. The order matches Swift's
/// `setupButtons` and its responsive split.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PagesToolbarAction {
    Insert,
    Append,
    Rotate,
    Copy,
    Paste,
    Extract,
    Delete,
    Exit,
}

impl PagesToolbarAction {
    const FIXED: [Self; 3] = [Self::Insert, Self::Append, Self::Rotate];
    const COLLAPSIBLE: [Self; 5] = [
        Self::Copy,
        Self::Paste,
        Self::Extract,
        Self::Delete,
        Self::Exit,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::Insert => "pages-toolbar-insert",
            Self::Append => "pages-toolbar-append",
            Self::Rotate => "pages-toolbar-rotate",
            Self::Copy => "pages-toolbar-copy",
            Self::Paste => "pages-toolbar-paste",
            Self::Extract => "pages-toolbar-extract",
            Self::Delete => "pages-toolbar-delete",
            Self::Exit => "pages-toolbar-exit",
        }
    }

    fn title_key(self) -> &'static str {
        match self {
            Self::Insert => "pages.insertPage",
            Self::Append => "pages.appendFile",
            Self::Rotate => "pages.rotate",
            Self::Copy => "Copy",
            Self::Paste => "pages.paste",
            Self::Extract => "pages.extract",
            Self::Delete => "Delete",
            Self::Exit => "pages.exit",
        }
    }

    fn icon(self) -> &'static [u8] {
        match self {
            Self::Insert => PAGES_INSERT_SVG,
            Self::Append => PAGES_APPEND_SVG,
            Self::Rotate => PAGES_ROTATE_SVG,
            Self::Copy => PAGES_COPY_SVG,
            Self::Paste => PAGES_PASTE_SVG,
            Self::Extract => PAGES_EXTRACT_SVG,
            Self::Delete => PAGES_DELETE_SVG,
            Self::Exit => PAGES_EXIT_SVG,
        }
    }

    fn enabled(self, selected_count: usize, has_clipboard: bool) -> bool {
        match self {
            Self::Insert | Self::Append | Self::Exit => true,
            Self::Rotate | Self::Copy | Self::Extract | Self::Delete => selected_count > 0,
            Self::Paste => has_clipboard,
        }
    }

    fn width(self) -> f32 {
        let title = tr(self.title_key());
        let text_width: f32 = title
            .chars()
            .map(|ch| if ch.is_ascii() { 7.0 } else { 13.0 })
            .sum();
        // 10 left + 22 icon + 5 spacing + title + 12 right.
        49.0 + text_width
    }
}

/// Pane width animation, mirroring a short ease-out slide.
#[derive(Clone, Copy)]
struct PaneAnimation {
    from: Pixels,
    to: Pixels,
    started: Instant,
}
const PANE_ANIM_DURATION: Duration = Duration::from_millis(180);

/// Which format panel the right inspector currently hosts. Mirrors macOS
/// `PDFInspectorPanelController.currentPanelType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InspectorPanel {
    Text,
    Image,
    Vector,
    Link,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LinkMode {
    Page,
    Web,
}

pub struct PdfWindow {
    path: PathBuf,
    /// Tab strip supplied by the window-level host each frame, inserted below
    /// the toolbar to match macOS's native document tabs.
    tab_bar: Option<AnyElement>,
    sidebar_open: bool,
    /// Native glass behind the sidebar, matching the Library window.
    chrome: crate::chrome::WindowChrome,
    sidebar_anim: Option<PaneAnimation>,
    /// Width remembered so collapsing then expanding restores the same size.
    sidebar_restored_width: Pixels,
    inspector_anim: Option<PaneAnimation>,
    /// Animated width; 0 while collapsed, `inspector_width` while expanded.
    inspector_visible_width: Pixels,
    inspector_open: bool,
    /// Current format panel type and its greyed-out state. macOS keeps the
    /// split open when a session ends and only greys the panel out.
    inspector_panel: Option<InspectorPanel>,
    inspector_dimmed: bool,
    /// Image Format panel working values and aspect-ratio lock.
    image_width: f32,
    image_height: f32,
    image_aspect_locked: bool,
    /// Link Format panel mode/page state.
    link_mode: LinkMode,
    link_page: usize,
    /// Mirrors ArcPDFKit `Document.isPagesViewActive`: page organizer owns the
    /// document surface while open. It is a panel, not a `WorkMode` case.
    pages_view_active: bool,
    pages_closing: bool,
    page_selection: PageSelection,
    pages_error: Option<String>,
    /// Bottom-right transient page indicator, matching macOS
    /// `PDFPageNumberView`'s fade and auto-hide behaviour.
    page_indicator: PageIndicatorState,
    page_indicator_page: usize,
    /// PageView-style bookmark corner: hover-revealed, always visible on the
    /// Bookmark sidebar tab, and tinted by the current page's bookmark state.
    bookmark_corner: BookmarkCornerState,
    bookmark_hover: bool,
    bookmark_tab_selected: bool,
    bookmark_page: usize,
    page_bookmarked: bool,
    pages_scroll_handle: ScrollHandle,
    pages_transition: Option<PagesTransition>,
    pages_transition_token: u64,
    pages_overlay_width: Pixels,
    pages_viewport_height: Pixels,
    pages_more_open: bool,
    /// In-app page clipboard (single-page PDF bytes + count), mirroring
    /// ArcPDFKit `PageClipboard`.
    page_clipboard: Vec<u8>,
    page_clipboard_count: usize,
    /// Active thumbnail drag: (source page index, current target slot).
    pages_drag: Option<(usize, usize)>,
    /// Mirrors `toolsPopover?.isShown`: transient launcher, not a work mode.
    tools_popover_open: bool,
    /// Full-screen watermark workspace launched from Tools → Watermark.
    watermark: WatermarkWorkspaceState,
    sidebar_width: Pixels,
    inspector_width: Pixels,
    sidebar_drag: Option<PaneDrag>,
    /// Width to persist once the current split drag ends.
    pending_split_width: Option<(crate::chrome::PaneEdge, Pixels)>,
    actor: PdfiumActor,
    pub(crate) reader: Entity<PdfView>,
    /// Page navigation history (back/forward). Mirrors Swift `PDFView`
    /// `navigationHistoryManager`; one per document view, never persisted.
    navigation_history: navigation_history::NavigationHistoryManager,
    navigation: Entity<NavigationPanelState>,
    /// Left sidebar mode: navigation panels or AI chat.
    sidebar_mode: SidebarMode,
    ai_panel: Entity<crate::ai_panel::AiPanel>,
    /// Per-page text prefetched from the PDF actor for AI read-only tools.
    ai_page_texts: std::sync::Arc<std::sync::RwLock<Vec<String>>>,
    focus: FocusHandle,
    save_status: SaveStatus,
    /// Set when a close request was deferred until an in-flight save finishes.
    close_after_save: bool,
    /// Set by page-resource-release events; consumed in `render` where a
    /// `Window` is available to run the save action.
    pending_page_release_save: bool,
    title_menu_open: bool,
    /// Right-click context menu: `None` means closed, `Some` stores its
    /// window position and the text under the selection at open time.
    context_menu: Option<(gpui::Point<Pixels>, crate::context_menu::ContextMenuState)>,
    /// Overlay scrollbar for the PDF viewport (quiet-md style).
    scrollbar: Option<crate::scrollbar::ScrollBar>,
    /// Last selection text, mirrored from `SelectionChanged` for the menu.
    selection_text: Option<SharedString>,
    selected_annotation: Option<arc_pdf_canvas::AnnotationSelection>,
    annotation_panel: Option<AnnotationPanelState>,
    /// Active text-edit session, created from an async `TextModel` snapshot.
    text_session: Option<arc_pdf_canvas::TextEditSession>,
    /// Session id registered with the actor when the text session began.
    text_session_id: Option<u64>,
    /// Character index returned by the last Edit-text hit test.
    text_caret: usize,
    /// Live text-format state shown in the inspector when a session is active.
    text_format: TextFormatState,
    /// IME composing (marked) text. Kept out of the page model until commit;
    /// drawn as a capsule anchored at the caret (phase 4).
    marked_text: Option<String>,
    /// Created image objects, keyed by page/index, for transform/delete undo.
    image_objects: HashMap<(arc_pdf_model::PageId, usize), arc_pdf_engine::ImageEdit>,
    /// Matrices of existing PDF image objects discovered by the Edit detector.
    page_images: HashMap<(arc_pdf_model::PageId, usize), ObjectMatrix>,
    /// Matrices of existing PDF path objects; only the selection tool edits
    /// these, matching macOS `VectorGraphicEditSession`.
    page_vectors: HashMap<(arc_pdf_model::PageId, usize), ObjectMatrix>,
    selected_vector: Option<(arc_pdf_model::PageId, usize)>,
    vector_drag: Option<(Vec2, ObjectMatrix)>,
    /// Final matrix from a drag, committed once on mouse-up.
    image_pending: Option<((arc_pdf_model::PageId, usize), ObjectMatrix)>,
    vector_pending: Option<((arc_pdf_model::PageId, usize), ObjectMatrix)>,
    /// Currently selected image object and its in-flight drag snapshot.
    selected_image: Option<(arc_pdf_model::PageId, usize)>,
    image_drag: Option<(Vec2, arc_pdf_engine::ObjectMatrix)>,
    /// Detached image object token + original index for the active drag
    /// (Swift `isDetached` / `detachIndex`). `Some` means the PDF object is
    /// currently removed and the floating overlay is showing.
    image_detached: Option<(usize, usize)>,
    /// Extracted transparent image for the drag overlay (Swift extractedImage).
    image_drag_bitmap: Option<std::sync::Arc<gpui::RenderImage>>,
    /// URL buffer for the active link annotation.
    link_url: String,
    /// Whether the Link URL draft panel is visible.
    link_panel_open: bool,
    /// Page and point captured when the Link URL panel was opened.
    pending_link: Option<(arc_pdf_model::PageId, Vec2)>,
    /// Existing link annotation being edited instead of created.
    pending_link_state: Option<arc_pdf_model::AnnotationState>,
    /// Anchored panel shown after a text selection gesture completes.
    markup_panel: Entity<TextMarkupPanel>,
    /// Markup work-mode toolbar; only visible in `WorkMode::Markup`.
    markup_toolbar: Entity<MarkupToolbar>,
    /// Edit work-mode toolbar; only visible in `WorkMode::Edit`.
    edit_toolbar: Entity<EditToolbar>,
    /// Fill & Sign work-mode toolbar; only visible in `WorkMode::FillSign`.
    fillsign_toolbar: Entity<FillSignToolbar>,
    /// Pending Fill & Sign content block, committed on Enter.
    fillsign_draft: Option<FillSignDraft>,
    /// Font size of the pending block, mirroring Swift `defaultFontSize`.
    fillsign_font_size: f32,
    /// Swift `SignatureLibrary`: persisted transparent-PNG signatures.
    signature_library: crate::signature_library::SignatureLibrary,
    signature_popover_open: bool,
    add_signature_open: bool,
    signature_source: signature::SignatureSource,
    signature_text: String,
    signature_text_focus: FocusHandle,
    signature_draw_points: Vec<Vec2>,
    signature_drawing: bool,
    signature_add_image: Option<Vec<u8>>,
    /// Focused form widget for direct value editing.
    active_form_field: Option<FormFieldFocus>,
    /// Swift `ReadToolController.markupMode`: when set, a completed text
    /// selection creates a markup directly instead of showing the panel.
    markup_style: Option<MarkupStyle>,
    /// Markup opacity chosen in the toolbar colour popover (0..1).
    markup_opacity: f32,
    /// Mirrors Swift's per-document UndoManager canUndo/canRedo menu state.
    pub(crate) can_undo: bool,
    pub(crate) can_redo: bool,
}

impl PdfWindow {
    /// Document path shown by the owning tab strip.
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub(crate) fn set_tab_bar(&mut self, tab_bar: AnyElement) {
        self.tab_bar = Some(tab_bar);
    }

    pub(crate) fn clear_tab_bar(&mut self) {
        self.tab_bar = None;
    }

    /// Accessors used by the tabbed window host to run the existing save-then-
    /// close flow for the active document.
    pub fn actor(&self) -> arc_pdf_worker::PdfiumActor {
        self.actor.clone()
    }

    pub fn is_saving(&self) -> bool {
        self.save_status == SaveStatus::Saving
    }

    pub fn mark_close_after_save(&mut self, cx: &mut Context<Self>) {
        self.close_after_save = true;
        cx.notify();
    }

    /// Run an async PDFium operation and apply its result to the live window.
    /// Encodes the repeated weak-entity upgrade + `update_entity` boilerplate;
    /// `done` owns whatever reload / history / notify tail the caller needs.
    fn spawn_actor_op<T, Fut, Done>(cx: &mut Context<Self>, future: Fut, done: Done)
    where
        T: Send + 'static,
        Fut: Future<Output = T> + Send + 'static,
        Done: FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    {
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let value = future.await;
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| done(window, value, cx));
            }
        })
        .detach();
    }

    /// Shared completion for annotation mutations: repaint AP layers, refresh
    /// undo state and notify. Kept as a function item so callers can pass it
    /// directly to [`Self::spawn_actor_op`].
    fn annotation_op_done<T>(window: &mut Self, _: T, cx: &mut Context<Self>) {
        window
            .reader
            .update(cx, |reader, cx| reader.reload_annotations(cx));
        window.refresh_history_status(cx);
        cx.notify();
    }

    /// Reload the bookmarked state of `page` for the corner icon, mirroring
    /// macOS `document.userBookmarkedPageIndices.contains(pageIndex)`.
    fn refresh_bookmark_state(&mut self, page: usize, cx: &mut Context<Self>) {
        self.bookmark_page = page;
        let actor = self.actor.clone();
        Self::spawn_actor_op(cx, actor.user_bookmarks(), move |window, result, cx| {
            let marked = result
                .ok()
                .and_then(|result| result.ok())
                .is_some_and(|bookmarks| {
                    bookmarks
                        .iter()
                        .any(|item| item.page.is_some_and(|id| id.0 as usize == page))
                });
            window.page_bookmarked = marked;
            cx.notify();
        });
    }

    /// PageView bookmark corner tap: add or remove the current page bookmark.
    fn toggle_bookmark(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let page = self.reader.read(cx).current_page();
        let title = format!("Page {}", page + 1);
        let top_y = self
            .reader
            .read(cx)
            .page_size(page)
            .map(|size| size.height)
            .unwrap_or(-1.0);
        let actor = self.actor.clone();
        Self::spawn_actor_op(
            cx,
            actor.toggle_user_bookmark(page, title, top_y),
            move |window, result, cx| {
                if let Ok(Ok(marked)) = result {
                    window.page_bookmarked = marked;
                }
                let page = window.bookmark_page;
                window.refresh_bookmark_state(page, cx);
                cx.notify();
            },
        );
    }

    pub fn observe_window_bounds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        observe_frame(WindowFrameKey::Pdf, window, cx);

        // macOS `windowShouldClose` → DocumentSaveManager: flush pending work
        // before letting the window (and its actor) go away. The callback is
        // synchronous, so we defer the async dirty check + save and close the
        // window from the save completion instead.
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, app| {
            let Some(this) = weak.upgrade() else {
                return true;
            };
            // macOS `PDFView.deinit` saves the reading position on close.
            // Do this on every close path, including after a save-triggered
            // close (which re-enters this callback).
            {
                let (path, page_index, y_offset) = this.read_with(app, |this, _| {
                    let (page, offset) = this.reader.read(app).reading_position();
                    (this.path.clone(), page, offset)
                });
                arc_pdf_library::update_reading_position(&path, page_index, y_offset);
            }
            if this.read(app).close_after_save {
                // Save completion already requested this close.
                return true;
            }
            if this.read(app).save_status == SaveStatus::Saving {
                // A save is in flight; its completion will close the window.
                return false;
            }
            let handle = window.window_handle();
            let weak = weak.clone();
            app.spawn(async move |app| {
                let Some(this) = weak.upgrade() else {
                    return;
                };
                let actor = this.read_with(app, |this, _| this.actor.clone());
                let Ok(Ok(dirty)) = actor.is_dirty().await else {
                    // Actor unavailable — nothing left to save; let it close.
                    this.update(app, |this, _| this.close_after_save = true);
                    let _ = app.update_window(handle, |_, window, _| window.remove_window());
                    return;
                };
                if !dirty {
                    this.update(app, |this, _| this.close_after_save = true);
                    let _ = app.update_window(handle, |_, window, _| window.remove_window());
                    return;
                }
                this.update(app, |this, _| this.close_after_save = true);
                let _ = app.update_window(handle, |_, window, cx| {
                    if let Some(this) = weak.upgrade() {
                        this.update(cx, |this, cx| this.save(window, cx));
                    }
                });
            })
            .detach();
            // Always veto the first request; the async path re-opens the
            // question after saving (or closes directly when clean).
            false
        });
    }

    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let (sidebar_open, sidebar_width_pt) = crate::settings::pdf_sidebar();
        let actor = PdfiumActor::spawn(cx, cx.background_executor());
        let navigation = cx.new(|cx| NavigationPanelState::new(actor.clone(), cx));
        cx.subscribe(
            &navigation,
            |this, _, event: &NavigationPanelChanged, cx| {
                this.bookmark_tab_selected = event.0 == NavigationPanel::Bookmark;
                cx.notify();
            },
        )
        .detach();
        // Record page navigations from the outline/bookmark/thumbnail panels
        // (Swift routes these through `go(pageIndex:offset:)`). Search hits and
        // annotation selections intentionally bypass history.
        cx.subscribe(
            &navigation,
            |this, _, event: &NavigationEvent, _cx| match event {
                NavigationEvent::SelectPage(index) => this.record_navigation(*index, 0.0),
                NavigationEvent::SelectPageWithOffset { page, y } => {
                    this.record_navigation(*page, *y)
                }
                _ => {}
            },
        )
        .detach();
        let ai_panel = cx.new(crate::ai_panel::AiPanel::new);
        let reader = cx.new(|cx| PdfView::new(actor.clone(), cx));
        cx.subscribe(&reader, |this, _, event: &PageIndicatorRequested, cx| {
            // First layout seeds the navigation history from the reading
            // position (Swift's lazy `navigationHistoryManager`); `seed` is
            // a no-op once a current entry exists.
            this.seed_navigation_history(cx);
            this.page_indicator_page = event.0;
            this.page_indicator.show();
            if event.0 != this.bookmark_page {
                this.refresh_bookmark_state(event.0, cx);
            }
            cx.notify();
        })
        .detach();
        cx.subscribe(&reader, |this, _, event: &LinkActivated, cx| {
            match &event.target {
                LinkTarget::Uri(url) => crate::platform::native_open_url(url),
                LinkTarget::Destination { page, y } => {
                    this.navigate_to(*page, *y, cx);
                }
            }
        })
        .detach();
        cx.subscribe(&reader, |this, _, event: &AnnotationSelected, cx| {
            this.selected_annotation = Some(event.0);
            cx.notify();
        })
        .detach();
        cx.subscribe(
            &reader,
            |this, _, event: &AnnotationPanelRequested, cx| match event.annotation.clone() {
                Some(snapshot) => this.open_annotation_panel(snapshot, event.bounds, cx),
                None => this.close_annotation_panel(cx),
            },
        )
        .detach();
        cx.subscribe(&reader, |this, _, _: &AnnotationEdited, cx| {
            this.refresh_history_status(cx);
        })
        .detach();
        // macOS `PageView.deinit`: when a page's render resources are released
        // after scrolling away, flush pending work to disk if the document is
        // dirty. Explicit save and close-save remain in place; this is an
        // additional safety net, not a replacement.
        // Read-mode ink drag: commit the translation on the actor, then
        // reload annotation layers (ink edits don't advance content generation).
        cx.subscribe(&reader, |this, _, event: &InkDragCommitted, cx| {
            log::info!(
                "[InkDrag] window got InkDragCommitted page={:?} index={} dx={:.2} dy={:.2}",
                event.page,
                event.index,
                event.dx,
                event.dy
            );
            let actor = this.actor.clone();
            let weak = cx.entity().downgrade();
            let reader = this.reader.downgrade();
            let page = event.page;
            let index = event.index;
            let dx = event.dx;
            let dy = event.dy;
            cx.spawn(async move |_, cx| {
                let moved = actor.move_ink_annotation(page, index, dx, dy).await;
                log::info!(
                    "[InkDrag] window actor.move result={:?}",
                    moved.as_ref().map(|r| r.as_ref().map(|b| *b))
                );
                if matches!(moved, Ok(Ok(true))) {
                    if let (Some(this), Some(reader)) = (weak.upgrade(), reader.upgrade()) {
                        // The vector layer already moved in place during the
                        // drag; only sync metadata, don't rebuild (no flash).
                        cx.update_entity(&reader, |reader, cx| {
                            reader.sync_annotation_rect_after_move(page, index, cx)
                        });
                        cx.update_entity(&this, |this, cx| {
                            this.refresh_history_status(cx);
                            cx.notify();
                        });
                    }
                }
            })
            .detach();
        })
        .detach();
        cx.subscribe(&reader, |this, _, _: &PageResourcesReleased, _cx| {
            if this.save_status == SaveStatus::Saving {
                return;
            }
            // Defer the dirty check + save to `render`, where a `Window` is
            // available to run the save action.
            this.pending_page_release_save = true;
        })
        .detach();
        cx.subscribe(&reader, |this, _, event: &EditActionRequested, cx| {
            if event.phase == EditPhase::Up {
                this.commit_image_drag(cx);
                this.commit_vector_drag(cx);
                this.image_drag = None;
                this.vector_drag = None;
                return;
            }
            if event.phase == EditPhase::Move {
                this.move_image(event, cx);
                this.move_vector(event, cx);
                return;
            }
            let page = arc_pdf_model::PageId(event.page as u32);
            let point = Vec2::new(event.x, event.y);
            let index = event.element.as_ref().map(|element| element.index);
            let kind = event.element.as_ref().map(|element| element.kind.clone());
            match event.tool {
                ToolKind::Read => match kind {
                    Some(PageElementKind::Paragraph(paragraph)) => {
                        this.open_text_edit_for_paragraph(paragraph, point, cx);
                    }
                    Some(PageElementKind::Image { matrix }) => {
                        if let Some(index) = index {
                            this.select_page_image(page, index, matrix, point, cx);
                        }
                    }
                    Some(PageElementKind::Vector { matrix, .. }) => {
                        if let Some(index) = index {
                            this.select_page_vector(page, index, matrix, point, cx);
                        }
                    }
                    Some(PageElementKind::Link { .. }) => {
                        if let Some(index) = index {
                            this.begin_link_edit_existing(event, index, cx);
                        } else {
                            this.begin_link_edit(event, cx);
                        }
                    }
                    None => {
                        // macOS EditController: an outside click ends the
                        // session and greys the format panel out, but never
                        // collapses the inspector split.
                        this.end_text_session(cx);
                        this.gray_inspector_panel(cx);
                    }
                },
                ToolKind::Text => {
                    if let Some(PageElementKind::Paragraph(paragraph)) = kind {
                        this.open_text_edit_for_paragraph(paragraph, point, cx);
                        return;
                    }
                    if kind.is_some() {
                        // Non-paragraph elements are treated as blank space in
                        // Text mode, matching Swift's `default: createNewElement`.
                        this.begin_new_text(page, point, cx);
                        return;
                    }
                    // Cache not warm yet: allow the paragraph detector one
                    // last synchronous-equivalent actor hit before creating.
                    let actor = this.actor.clone();
                    let weak = cx.entity().downgrade();
                    cx.spawn(async move |_, cx| {
                        let Ok(Ok(Some(paragraph))) = actor.paragraph_at(page, point).await else {
                            if let Some(this) = weak.upgrade() {
                                cx.update_entity(&this, |window: &mut Self, cx| {
                                    window.begin_new_text(page, point, cx);
                                });
                            }
                            return;
                        };
                        if let Some(this) = weak.upgrade() {
                            cx.update_entity(&this, |window: &mut Self, cx| {
                                window.open_text_edit_for_paragraph(paragraph, point, cx);
                            });
                        }
                    })
                    .detach();
                }
                ToolKind::Image => {
                    if let (Some(index), Some(PageElementKind::Image { matrix })) = (index, kind) {
                        this.select_page_image(page, index, matrix, point, cx);
                    } else if let Some(key) = this.image_at(event) {
                        let matrix = this
                            .image_objects
                            .get(&key)
                            .map(|edit| edit.matrix)
                            .or_else(|| this.page_images.get(&key).copied());
                        if let Some(matrix) = matrix {
                            this.select_page_image(key.0, key.1, matrix, point, cx);
                        } else {
                            this.begin_image_edit(event, cx);
                        }
                    } else {
                        this.begin_image_edit(event, cx);
                    }
                }
                ToolKind::Link => {
                    if let (Some(index), Some(PageElementKind::Link { .. })) = (index, kind) {
                        this.begin_link_edit_existing(event, index, cx);
                    } else {
                        this.begin_link_edit(event, cx);
                    }
                }
                _ => {}
            }
        })
        .detach();
        let markup_panel = cx.new(|_| TextMarkupPanel::new());
        let markup_toolbar = cx.new(|_| MarkupToolbar::new());
        let edit_toolbar = cx.new(|_| EditToolbar::new());
        let fillsign_toolbar = cx.new(|_| FillSignToolbar::new());
        cx.subscribe(
            &fillsign_toolbar,
            |this, _, event: &FillSignToolSelected, cx| {
                this.switch_tool(WorkMode::FillSign, event.0.view_tool(), cx);
                // Swift shows the signature library when Signature is selected.
                this.signature_popover_open = event.0 == crate::FillSignTool::Signature;
                cx.notify();
            },
        )
        .detach();
        cx.subscribe(&reader, |this, _, event: &FillSignActionRequested, cx| {
            this.on_fillsign_action(event, cx);
        })
        .detach();
        cx.subscribe(&edit_toolbar, |this, _, event: &EditToolSelected, cx| {
            let kind = match event.0 {
                EditTool::Select => ToolKind::Read,
                EditTool::Text => ToolKind::Text,
                EditTool::Image => ToolKind::Image,
                EditTool::Link => ToolKind::Link,
            };
            // Swift `endActiveSession()` before changing creation mode.
            // Clear the window-level text session too, otherwise the guard in
            // begin_text_edit_with_model would skip every later paragraph click.
            this.end_text_session(cx);
            this.cancel_image_drag_visuals(cx);
            this.selected_image = None;
            this.selected_vector = None;
            this.image_drag = None;
            this.image_pending = None;
            this.vector_drag = None;
            this.vector_pending = None;
            match event.0 {
                EditTool::Select => this.gray_inspector_panel(cx),
                EditTool::Text => this.show_inspector_panel(InspectorPanel::Text, cx),
                EditTool::Image => this.show_inspector_panel(InspectorPanel::Image, cx),
                EditTool::Link => this.show_inspector_panel(InspectorPanel::Link, cx),
            }
            this.switch_tool(WorkMode::Edit, kind, cx);
        })
        .detach();
        cx.subscribe(&reader, |this, _, event: &SelectionChanged, cx| {
            // `SelectionChanged` also fires during a drag: keep the anchor up
            // to date but do not reveal the panel until mouse up commits it.
            if event.selection.is_none() {
                this.markup_panel.update(cx, |panel, cx| panel.dismiss(cx));
            } else {
                this.markup_panel.update(cx, |panel, cx| {
                    panel.update_selection(event.selection.clone(), event.bounds, cx);
                });
            }
            this.selection_text = event
                .selection
                .as_ref()
                .map(|s| SharedString::from(s.text.clone()))
                .filter(|s| !s.is_empty());
        })
        .detach();
        cx.subscribe(&reader, |this, _, event: &SelectionCommitted, cx| {
            // Swift `showSelectionPanelIfNeeded`: markupMode present means
            // create the annotation directly, no floating panel.
            if let Some(style) = this.markup_style {
                this.reader.update(cx, |reader, cx| {
                    reader.create_markup(&event.selection, style, cx)
                });
                this.refresh_history_status(cx);
                this.reader
                    .update(cx, |reader, cx| reader.clear_selection(cx));
                return;
            }
            this.markup_panel.update(cx, |panel, cx| panel.commit(cx));
        })
        .detach();
        cx.subscribe(
            &markup_toolbar,
            |this, _, event: &MarkupToolSelected, cx| {
                this.on_markup_tool_selected(event.0, cx);
            },
        )
        .detach();
        cx.subscribe(
            &markup_toolbar,
            |this, _, event: &MarkupOpacityChanged, cx| {
                this.markup_opacity = event.0;
                cx.notify();
            },
        )
        .detach();
        cx.subscribe(
            &markup_toolbar,
            |this, _, event: &MarkupColorChanged, cx| {
                if let Some(style) = this.markup_style.as_mut() {
                    style.color = event.0;
                }
                let cursor = this.markup_style.map(|style| style.subtype);
                this.reader.update(cx, |reader, cx| {
                    reader.set_markup_cursor(cursor, event.0, cx)
                });
                cx.notify();
            },
        )
        .detach();
        cx.subscribe(
            &markup_toolbar,
            |this, _, event: &MarkupStrokeChanged, cx| {
                // macOS stroke delegate: pen/highlighter colour, opacity, width.
                let color = event.color;
                let alpha = if event.highlighter {
                    0.5
                } else {
                    event.opacity
                };
                this.reader.update(cx, |reader, cx| {
                    reader.set_draw_style(color, alpha, event.line_width, cx);
                });
                cx.notify();
            },
        )
        .detach();
        cx.subscribe(
            &markup_toolbar,
            |this, _, event: &MarkupShapeChanged, cx| {
                // macOS shape delegate: border colour + line width (fill colour is
                // stored on the toolbar until shape fill persistence is wired).
                this.reader.update(cx, |reader, cx| {
                    reader.set_draw_style(event.color, 1.0, event.line_width, cx);
                });
                let _ = event.fill;
                cx.notify();
            },
        )
        .detach();
        cx.subscribe(
            &markup_toolbar,
            |this, _, event: &MarkupStampSelected, cx| {
                this.reader
                    .update(cx, |reader, cx| reader.set_stamp_text(event.0.clone(), cx));
            },
        )
        .detach();
        cx.subscribe(&markup_panel, |this, _, event: &MarkupRequested, cx| {
            this.reader.update(cx, |reader, cx| {
                reader.create_markup(
                    &event.selection,
                    arc_pdf_model::MarkupStyle {
                        subtype: event.subtype,
                        color: arc_pdf_model::MarkupStyle::default().color,
                    },
                    cx,
                );
            });
            // A committed markup registers a reversible command on the actor.
            this.refresh_history_status(cx);
        })
        .detach();
        cx.subscribe(&markup_panel, |_, _, event: &LookupRequested, _cx| {
            crate::platform::native_lookup(&event.text);
        })
        .detach();
        cx.subscribe(&markup_panel, |_, _, event: &TranslateRequested, _cx| {
            crate::platform::native_translate(&event.text);
        })
        .detach();
        cx.subscribe(
            &ai_panel,
            |this, _, event: &crate::ai_panel::AiPanelEvent, cx| {
                match event {
                    crate::ai_panel::AiPanelEvent::GoToPage(page) => {
                        this.navigate_to(page.saturating_sub(1), 0.0, cx);
                    }
                    crate::ai_panel::AiPanelEvent::InsertOutline { .. } => {
                        // Outline insertion requires creating bookmarks via the actor;
                        // the panel emits this after user confirmation.
                    }
                }
            },
        )
        .detach();
        reader.update(cx, |reader, cx| reader.observe_navigation(&navigation, cx));
        navigation.update(cx, |nav, cx| nav.observe_pdf_view(&reader, cx));
        let navigation_weak = navigation.downgrade();
        let actor_for_open = actor.clone();
        let open_path = path.clone();
        let restore_path = open_path.clone();
        let reader_weak = reader.downgrade();
        cx.spawn(async move |_, cx| {
            if let Ok(Ok(info)) = actor_for_open.open(open_path).await {
                if let Some(reader) = reader_weak.upgrade() {
                    cx.update_entity(&reader, |view, cx| view.set_document(info.page_sizes, cx));
                    // macOS `PDFViewController.restoreInitialReadingPosition`:
                    // restore the last page + page-relative offset, or start
                    // at the first page for a new document.
                    if let Some((page_index, y_offset)) =
                        arc_pdf_library::reading_position(&restore_path)
                    {
                        cx.update_entity(&reader, |view, cx| {
                            view.restore_reading_position(page_index, y_offset, cx);
                        });
                        arc_pdf_library::touch_last_opened_at(&restore_path);
                    }
                    if let Some(nav) = navigation_weak.upgrade() {
                        cx.update_entity(&nav, |nav, cx| {
                            nav.observe_pdf_view(&reader, cx);
                        });
                    }
                }
            }
        })
        .detach();
        Self {
            path,
            tab_bar: None,
            sidebar_open,
            chrome: crate::chrome::WindowChrome {
                glass: crate::chrome::GlassPanes::right(),
                ..Default::default()
            },
            sidebar_anim: None,
            sidebar_restored_width: px(sidebar_width_pt),
            inspector_anim: None,
            inspector_visible_width: px(0.),
            inspector_open: false,
            inspector_panel: None,
            inspector_dimmed: false,
            image_width: 0.0,
            image_height: 0.0,
            image_aspect_locked: false,
            link_mode: LinkMode::Web,
            link_page: 0,
            pages_view_active: false,
            pages_closing: false,
            page_selection: PageSelection::new(),
            pages_error: None,
            page_indicator: PageIndicatorState::default(),
            page_indicator_page: 0,
            bookmark_corner: BookmarkCornerState::default(),
            bookmark_hover: false,
            bookmark_tab_selected: false,
            bookmark_page: 0,
            page_bookmarked: false,
            pages_scroll_handle: ScrollHandle::new(),
            pages_transition: None,
            pages_transition_token: 0,
            pages_overlay_width: px(0.),
            pages_viewport_height: px(0.),
            pages_more_open: false,
            page_clipboard: Vec::new(),
            page_clipboard_count: 0,
            pages_drag: None,
            tools_popover_open: false,
            watermark: WatermarkWorkspaceState::new(cx),
            sidebar_width: if sidebar_open {
                px(sidebar_width_pt)
            } else {
                px(0.)
            },
            inspector_width: px(crate::settings::pdf_inspector_width()),
            sidebar_drag: None,
            pending_split_width: None,
            actor,
            reader,
            navigation_history: navigation_history::NavigationHistoryManager::new(),
            navigation,
            sidebar_mode: SidebarMode::Navigation,
            ai_panel,
            ai_page_texts: std::sync::Arc::new(std::sync::RwLock::new(Vec::new())),
            focus: cx.focus_handle(),
            save_status: SaveStatus::Idle,
            close_after_save: false,
            pending_page_release_save: false,
            title_menu_open: false,
            context_menu: None,
            scrollbar: None,
            selection_text: None,
            selected_annotation: None,
            annotation_panel: None,
            text_session: None,
            text_session_id: None,
            text_caret: 0,
            text_format: TextFormatState::default(),
            marked_text: None,
            image_objects: HashMap::new(),
            page_images: HashMap::new(),
            page_vectors: HashMap::new(),
            selected_vector: None,
            vector_drag: None,
            image_pending: None,
            vector_pending: None,
            selected_image: None,
            image_drag: None,
            image_detached: None,
            image_drag_bitmap: None,
            link_url: String::new(),
            link_panel_open: false,
            pending_link: None,
            pending_link_state: None,
            markup_panel,
            markup_toolbar,
            markup_style: None,
            markup_opacity: 1.0,
            edit_toolbar,
            fillsign_toolbar,
            fillsign_draft: None,
            fillsign_font_size: 14.0,
            signature_library: crate::signature_library::SignatureLibrary::load(),
            signature_popover_open: false,
            add_signature_open: false,
            signature_source: signature::SignatureSource::Typed,
            signature_text: String::new(),
            signature_text_focus: cx.focus_handle(),
            signature_draw_points: Vec::new(),
            signature_drawing: false,
            signature_add_image: None,
            active_form_field: None,
            can_undo: false,
            can_redo: false,
        }
    }

    /// Flush all transient drafts through the single commit boundary:
    /// hand-drawn annotation drafts go to the actor queue, and a committed
    /// text selection is dropped. Called by `save` and `switch_tool` so the
    /// two paths cannot drift (macOS `switchToTool` / `Document.save` both
    /// perform this boundary). ESC deliberately does NOT call it: cancelling
    /// must discard drafts instead of persisting them.
    fn flush_boundary(&mut self, cx: &mut Context<Self>) {
        self.reader
            .update(cx, |reader, cx| reader.commit_pending_annotations(cx));
    }

    /// Single save action: capture the visible-page sessions on the UI side,
    /// then commit and write once on the PDFium actor. The returned snapshot
    /// carries the new content generation back into the view.
    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.save_status == SaveStatus::Saving {
            return;
        }
        let actor = self.actor.clone();
        let path = self.path.clone();
        // Save is another Swift commit boundary; pending ink is written to
        // the actor queue before the save request on the same serial worker.
        self.flush_boundary(cx);
        let sessions = self.reader.read(cx).commit_data();
        let reader = self.reader.downgrade();
        self.save_status = SaveStatus::Saving;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = actor.save(&path, sessions).await;
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    window.save_status = match &result {
                        Ok(Ok(report)) => {
                            // §5.9 save-zero hook: after a successful single
                            // write the text session must report empty again.
                            if let Some(session) = window.text_session.as_mut() {
                                session.mark_saved();
                            }
                            window.text_session_id = None;
                            if let Some(reader) = reader.upgrade() {
                                cx.update_entity(&reader, |view, cx| {
                                    view.set_content_generation(
                                        report.snapshot.content_generation,
                                        cx,
                                    );
                                });
                            }
                            SaveStatus::Saved(report.outcome.committed_sessions)
                        }
                        Ok(Err(error)) => SaveStatus::Failed(error.to_string()),
                        Err(_) => SaveStatus::Failed("pdfium actor closed".to_string()),
                    };
                    cx.notify();
                });
                // A close request was deferred until this save completed.
                // Only close on success; a failed save keeps the window open
                // so the user can retry or copy their work.
                let close = matches!(result, Ok(Ok(_)))
                    && cx.update_entity(&this, |window, _| window.close_after_save);
                if close {
                    let handle = cx.window_handle();
                    let _ = cx.update_window(handle, |_, window, _| window.remove_window());
                }
            }
        })
        .detach();
    }

    fn on_save_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.pages_view_active {
            match event.keystroke.key.as_str() {
                "a" if event.keystroke.modifiers.platform => {
                    let count = self.reader.read(cx).page_count();
                    self.page_selection.select_all(count);
                    cx.notify();
                    return;
                }
                "delete" | "backspace" => {
                    self.delete_selected_page(cx);
                    return;
                }
                "escape" => {
                    self.exit_pages_mode_if_needed(cx);
                    return;
                }
                _ => {}
            }
        }
        if self
            .annotation_panel
            .as_ref()
            .is_some_and(|panel| panel.note_editing)
        {
            match event.keystroke.key.as_str() {
                "escape" => {
                    if let Some(panel) = self.annotation_panel.as_mut() {
                        panel.note_draft = panel.snapshot.contents.clone();
                        panel.note_editing = false;
                    }
                    cx.notify();
                    return;
                }
                "enter" => {
                    self.commit_annotation_note(cx);
                    return;
                }
                "backspace" => {
                    if let Some(panel) = self.annotation_panel.as_mut() {
                        panel.note_draft.pop();
                    }
                    cx.notify();
                    return;
                }
                _ => {}
            }
            if let Some(ch) = event
                .keystroke
                .key_char
                .as_ref()
                .and_then(|s| s.chars().next())
            {
                if !event.keystroke.modifiers.modified() {
                    if let Some(panel) = self.annotation_panel.as_mut() {
                        panel.note_draft.push(ch);
                    }
                    cx.notify();
                }
                return;
            }
        }
        if let Some(draft) = self.fillsign_draft.clone() {
            match event.keystroke.key.as_str() {
                "escape" => {
                    self.fillsign_draft = None;
                    cx.notify();
                    return;
                }
                "enter" => {
                    // Swift grows the free-text block as the user types.
                    let mut rect = draft.rect;
                    if draft.tool == arc_pdf_model::FillSignTool::Text {
                        rect.size.width = (24.0_f32)
                            .max(draft.text.chars().count() as f32 * rect.size.height * 0.55);
                    }
                    let edit = arc_pdf_model::FillSignEdit {
                        page: draft.page,
                        tool: draft.tool,
                        rect,
                        text: draft.text,
                        points: Vec::new(),
                        color: (0.0, 0.0, 0.0),
                        font_size: self.fillsign_font_size,
                        image_bytes: None,
                    };
                    if !edit.is_empty() {
                        self.commit_fillsign_edit(edit, cx);
                    } else {
                        self.fillsign_draft = None;
                        cx.notify();
                    }
                    return;
                }
                "backspace" => {
                    if let Some(active) = self.fillsign_draft.as_mut() {
                        active.text.pop();
                    }
                    cx.notify();
                    return;
                }
                _ => {}
            }
            // Printable characters (including IME composition) arrive through
            // the `EntityInputHandler` registered while the draft is pending.
            if event.keystroke.key_char.is_some() && !event.keystroke.modifiers.modified() {
                return;
            }
        }
        if self.active_form_field.is_some() {
            match event.keystroke.key.as_str() {
                "escape" => {
                    self.active_form_field = None;
                    self.actor.reset_form_focus();
                    cx.notify();
                    return;
                }
                "enter" => {
                    self.commit_form_field(cx);
                    return;
                }
                "backspace" => {
                    if let Some(field) = self.active_form_field.as_mut() {
                        field.value.pop();
                    }
                    self.commit_form_field(cx);
                    return;
                }
                _ => {}
            }
            if let Some(ch) = event
                .keystroke
                .key_char
                .as_ref()
                .and_then(|s| s.chars().next())
            {
                if !event.keystroke.modifiers.modified() {
                    if let Some(field) = self.active_form_field.as_mut() {
                        field.value.push(ch);
                    }
                    self.commit_form_field(cx);
                }
                return;
            }
        }
        if self.link_panel_open {
            match event.keystroke.key.as_str() {
                "escape" => {
                    self.cancel_link_edit(cx);
                    return;
                }
                "enter" => {
                    self.commit_link_edit(cx);
                    return;
                }
                "backspace" => {
                    self.link_url.pop();
                    cx.notify();
                    return;
                }
                _ => {}
            }
            if event.keystroke.key_char.is_some() && !event.keystroke.modifiers.modified() {
                if let Some(ch) = event
                    .keystroke
                    .key_char
                    .as_ref()
                    .and_then(|s| s.chars().next())
                {
                    self.link_url.push(ch);
                    cx.notify();
                }
                return;
            }
        }
        if self.text_session.is_some() && event.keystroke.key.as_str() == "enter" {
            self.commit_text_edit(window, cx);
            return;
        }
        if self.text_session.is_some()
            && event.keystroke.key_char.is_some()
            && !event.keystroke.modifiers.modified()
        {
            // Printable text (including IME composition) is delivered through
            // the `EntityInputHandler` registered during paint, not raw key
            // events. Stop it here so it never reaches global shortcuts.
            return;
        }
        if self.text_session.is_some() && event.keystroke.key.as_str() == "backspace" {
            self.backspace_text(cx);
            return;
        }
        if event.keystroke.key.as_str() == "escape" {
            self.cancel_tool(window, cx);
            return;
        }
        let save_modifier = if cfg!(target_os = "macos") {
            event.keystroke.modifiers.platform
        } else {
            event.keystroke.modifiers.control
        };
        if save_modifier && event.keystroke.key.as_str() == "s" {
            self.save(window, cx);
        }
    }

    /// Cancel the active draft without committing, then return to read mode.
    pub fn cancel_tool(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.close_annotation_panel(cx);
        if self.tools_popover_open {
            self.close_tools_popover(cx);
            return;
        }
        if self.watermark.active {
            self.close_watermark_workspace(cx);
            return;
        }
        if self.pages_view_active {
            self.pages_view_active = false;
            self.reader
                .update(cx, |reader, cx| reader.set_pages_view_active(false, cx));
            self.page_selection.clear();
            self.pages_error = None;
            cx.notify();
            return;
        }
        self.fillsign_draft = None;
        self.active_form_field = None;
        self.actor.reset_form_focus();
        self.cancel_link_edit(cx);
        self.cancel_image_drag_visuals(cx);
        self.selected_image = None;
        self.image_drag = None;
        self.image_pending = None;
        self.selected_vector = None;
        self.vector_drag = None;
        self.vector_pending = None;
        self.edit_toolbar
            .update(cx, |toolbar, cx| toolbar.reset_to_select(cx));
        self.reader
            .update(cx, |reader, cx| reader.clear_text_edit_frame(cx));
        // Cancel any pending text session slot on the actor first so a draft
        // is never persisted (§5.8 ESC semantics).
        if let Some(id) = self.text_session_id.take() {
            let actor = self.actor.clone();
            cx.spawn(async move |_, _| {
                let _ = actor.end_session(id).await;
            })
            .detach();
        }
        self.text_session = None;
        let ended = self
            .reader
            .update(cx, |reader, _| reader.end_tool_session());
        if let Some((id, _command)) = ended {
            let actor = self.actor.clone();
            cx.spawn(async move |_, _| {
                let _ = actor.end_session(id).await;
            })
            .detach();
        }
        self.switch_tool(WorkMode::Read, ToolKind::Read, cx);
    }

    /// Open an existing paragraph at the clicked character, mirroring Swift
    /// `TextEditSession(document:pageView:paragraph:clickPoint:)`.
    fn open_text_edit_for_paragraph(
        &mut self,
        paragraph: ParagraphSnapshot,
        point: Vec2,
        cx: &mut Context<Self>,
    ) {
        let local = arc_pdf_engine::paragraph_caret_at(&paragraph, point);
        let caret = (paragraph.start + local).min(paragraph.end);
        self.text_caret = caret;
        self.reader.update(cx, |reader, cx| {
            reader.begin_text_edit_frame(&paragraph, caret, cx);
        });
        // macOS TextEditSession.startEditing() calls showFormatPanelOnStart()
        // synchronously. Reveal the inspector here instead of waiting for the
        // async actor session (whose early-return guard can otherwise skip it).
        self.show_inspector_panel(InspectorPanel::Text, cx);
        self.begin_text_edit(cx);
    }

    /// Begin a text-edit session on the current page. The text model is
    /// fetched on the actor (never synchronously on the UI thread) and used
    /// as the immutable baseline for the session.
    pub fn begin_text_edit(&mut self, cx: &mut Context<Self>) {
        let page = self.reader.read(cx).current_page();
        let actor = self.actor.clone();
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(before)) = actor.extract_text(arc_pdf_model::PageId(page as u32)).await
            else {
                return;
            };
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    window.begin_text_edit_with_model(before, cx);
                });
            }
        })
        .detach();
    }

    /// Install a text session from an already fetched model. Used both by the
    /// existing-paragraph path and by the empty `TextCreateSession` path.
    fn begin_text_edit_with_model(
        &mut self,
        before: arc_pdf_model::TextModel,
        cx: &mut Context<Self>,
    ) {
        if self.text_session.is_some() || self.text_session_id.is_some() {
            return;
        }
        let actor = self.actor.clone();
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(id)) = actor
                .begin_session(arc_pdf_worker::EditCommand::EditText(Box::new(
                    arc_pdf_worker::TextEdit {
                        before: before.clone(),
                        after: before.clone(),
                    },
                )))
                .await
            else {
                return;
            };
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    window.text_session = Some(arc_pdf_canvas::TextEditSession::new(before));
                    window.text_session_id = Some(id);
                    // macOS TextEditSession.showFormatPanelOnStart: open the
                    // inspector only once a text session actually exists.
                    window.show_inspector_panel(InspectorPanel::Text, cx);
                });
            }
        })
        .detach();
    }

    /// Swift `TextCreateSession`: clicking blank space in Text mode creates an
    /// empty text box at the click point and opens it for typing.
    fn begin_new_text(&mut self, page: arc_pdf_model::PageId, point: Vec2, cx: &mut Context<Self>) {
        let actor = self.actor.clone();
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let Ok(Ok((_index, before))) = actor.create_text(page, point, 12.0).await else {
                return;
            };
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    if window.text_session.is_some() || window.text_session_id.is_some() {
                        return;
                    }
                    let caret = before.characters.len();
                    let paragraph = ParagraphSnapshot {
                        page,
                        start: caret,
                        end: caret,
                        rect: Rect::new(point.x, point.y, 0.0, 16.0),
                        char_rects: Vec::new(),
                        text: String::new(),
                    };
                    window.text_caret = caret;
                    window.reader.update(cx, |reader, cx| {
                        reader.begin_text_edit_frame(&paragraph, caret, cx);
                    });
                    window.begin_text_edit_with_model(before, cx);
                });
            }
        })
        .detach();
    }

    /// Insert one character at the caret (keyboard fallback path).
    pub fn type_text(&mut self, ch: char, cx: &mut Context<Self>) {
        self.insert_text_at(self.text_caret, &ch.to_string(), cx);
    }

    /// Insert `text` at character index `at` as one reversible action.
    fn insert_text_at(&mut self, at: usize, text: &str, cx: &mut Context<Self>) {
        let Some(before) = self
            .text_session
            .as_ref()
            .map(|session| session.current().clone())
        else {
            return;
        };
        self.commit_insert(at, text, cx);
        self.push_text_preview(before, cx);
    }

    /// Mutate the model in place without write-back. Returns whether the model
    /// changed. Both single inserts and IME replacements use it so one user
    /// action maps to one undo entry (macOS `ParagraphMutation`).
    fn commit_insert(&mut self, at: usize, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(session) = self.text_session.as_mut() else {
            return false;
        };
        let mut next = session.current().clone();
        if next.objects.is_empty() {
            return false;
        }
        let index = at.min(next.characters.len());
        if text.is_empty() {
            self.text_caret = index;
            let caret = self.text_caret;
            self.reader
                .update(cx, |reader, cx| reader.update_text_edit_caret(caret, cx));
            cx.notify();
            return false;
        }
        let template = if index > 0 {
            next.characters.get(index - 1)
        } else {
            next.characters.get(index)
        };
        let (origin, rect, advance) = match template {
            Some(character) => (character.origin, character.rect, character.advance),
            None => (Vec2::new(0.0, 0.0), Rect::new(0.0, 0.0, 0.0, 0.0), 0.0),
        };
        let glyphs: Vec<GlyphInfo> = text
            .chars()
            .map(|ch| GlyphInfo {
                char_code: 0,
                semantic_text: ch.to_string(),
                semantic_source: SemanticTextSource::UnicodeMapping,
                semantic_span_id: None,
                semantic_span_index: 0,
                semantic_span_glyph_count: 1,
                origin,
                advance,
                rect,
                kerning_after: 0.0,
                is_hard_line_break: ch == '\n',
                is_soft_line_break: false,
            })
            .collect();
        if !next.insert_glyphs(index, glyphs) {
            return false;
        }
        if session.set_current(next) {
            self.text_caret = index + text.chars().count();
            let caret = self.text_caret;
            self.reader
                .update(cx, |reader, cx| reader.update_text_edit_caret(caret, cx));
            cx.notify();
            true
        } else {
            false
        }
    }

    /// Delete the character before the caret as one reversible action.
    pub fn backspace_text(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.text_session.as_mut() else {
            return;
        };
        let before = session.current().clone();
        let mut next = before.clone();
        if next.characters.is_empty() || self.text_caret == 0 {
            return;
        }
        let index = self.text_caret.min(next.characters.len()) - 1;
        if !next.delete_range(index..index + 1) {
            return;
        }
        if session.set_current(next) {
            self.text_caret = index;
            let caret = self.text_caret;
            self.reader
                .update(cx, |reader, cx| reader.update_text_edit_caret(caret, cx));
            self.push_text_preview(before, cx);
            cx.notify();
        }
    }

    /// Send one `before`→`after` step to the actor: write back, run
    /// `GenerateContent` and register one undo action, then adopt the new
    /// generation so stale tiles drop and the region repaints.
    fn push_text_preview(&mut self, before: arc_pdf_model::TextModel, cx: &mut Context<Self>) {
        let Some(session) = self.text_session.as_ref() else {
            return;
        };
        let after = session.current().clone();
        let page = session.page();
        if before == after {
            return;
        }
        let actor = self.actor.clone();
        let reader = self.reader.downgrade();
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(snapshot)) = actor.preview_text(page, before, after).await else {
                return;
            };
            if let Some(reader) = reader.upgrade() {
                cx.update_entity(&reader, |view, cx| {
                    view.apply_text_edit_generation(snapshot.content_generation, cx);
                });
            }
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    window.can_undo = snapshot.can_undo;
                    window.can_redo = snapshot.can_redo;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Effective font size at the caret, used by the inspector stepper.
    fn text_size_of_caret(&self) -> f32 {
        self.text_session
            .as_ref()
            .and_then(|session| session.current().characters.get(self.text_caret))
            .map(|character| character.font_size)
            .unwrap_or(12.0)
    }

    /// Apply a font-size change to the active text object, matching the
    /// Swift text format panel's user-visible effect.
    pub fn set_text_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        let Some(session) = self.text_session.as_mut() else {
            return;
        };
        let mut next = session.current().clone();
        let object_index = next
            .characters
            .get(self.text_caret)
            .map(|character| character.object_index)
            .unwrap_or(0);
        for character in &mut next.characters {
            if character.object_index == object_index {
                character.font_size = size;
            }
        }
        for object in &mut next.objects {
            if object.object_index == object_index {
                object.font_size = size;
            }
        }
        if session.set_current(next) {
            cx.notify();
        }
    }

    /// End the active text-edit session. Every keystroke already applied its
    /// change and registered one undo action, so leaving edit mode only closes
    /// the actor session and clears the caret chrome (macOS commit boundary).
    pub fn commit_text_edit(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.end_text_session(cx);
    }

    /// Close the text-edit surface without committing: every keystroke already
    /// applied its change and registered undo. Shared by Enter and history
    /// replay so the working model can never outlive the page state.
    pub fn end_text_session(&mut self, cx: &mut Context<Self>) {
        self.reader
            .update(cx, |reader, cx| reader.clear_text_edit_frame(cx));
        self.marked_text = None;
        let had_session = self.text_session.take().is_some();
        if let Some(id) = self.text_session_id.take() {
            let actor = self.actor.clone();
            cx.spawn(async move |_, _| {
                let _ = actor.end_session(id).await;
            })
            .detach();
        }
        if had_session {
            // macOS TextEditSession.hideFormatPanel: grey the panel out but
            // leave the inspector split open. Leaving Edit collapses it.
            self.gray_inspector_panel(cx);
        }
    }

    /// Switch the active tool through the Swift tool-switch order: compute
    /// the receipt on the view, commit any active session on the actor, then
    /// activate the new tool and refresh the generation snapshot.
    fn switch_tool(&mut self, mode: WorkMode, tool: ToolKind, cx: &mut Context<Self>) {
        // macOS `toggleEdit/toggleMarkup/...` all call `exitPagesModeIfNeeded`
        // before changing work mode.
        if self.pages_view_active {
            self.exit_pages_mode_if_needed(cx);
        }
        self.close_annotation_panel(cx);
        // macOS EditController.deactivate(): leaving Edit hides the format panel.
        if mode != WorkMode::Edit {
            self.clear_inspector_panel(cx);
            self.set_inspector_open(false, cx);
        }
        let reader = self.reader.clone();
        // Swift `switchToTool` calls `commitAllActiveSessions()` first: pen
        // strokes stay as draft layers until this boundary.
        self.flush_boundary(cx);
        if !matches!(tool, ToolKind::Image) {
            self.cancel_image_drag_visuals(cx);
            self.selected_image = None;
            self.image_drag = None;
        }
        if !matches!(tool, ToolKind::Link) {
            self.cancel_link_edit(cx);
        }
        if !matches!(tool, ToolKind::Text) {
            self.reader
                .update(cx, |reader, cx| reader.clear_text_edit_frame(cx));
        }
        if mode != WorkMode::FillSign {
            self.fillsign_draft = None;
            self.active_form_field = None;
            self.actor.reset_form_focus();
        }
        let (receipt, sessions) = reader.update(cx, |reader, _| reader.switch_tool(mode, tool));
        if receipt.dismiss_panel || receipt.clear_selection {
            reader.update(cx, |reader, cx| reader.clear_selection(cx));
            self.markup_panel.update(cx, |panel, cx| {
                panel.update_selection(None, None, cx);
            });
        }
        let actor = self.actor.clone();
        let reader_weak = reader.downgrade();
        cx.spawn(async move |this, cx| {
            for (id, command) in sessions {
                let _ = actor.commit_session(id, command).await;
            }
            if let (Ok(Ok(snapshot)), Some(reader)) =
                (actor.edit_snapshot().await, reader_weak.upgrade())
            {
                cx.update_entity(&reader, |view, cx| {
                    view.set_content_generation(snapshot.content_generation, cx);
                });
            }
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |_, cx| cx.notify());
            }
        })
        .detach();
    }

    fn set_read_tool(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.close_tools_popover(cx);
        self.edit_toolbar
            .update(cx, |toolbar, cx| toolbar.reset_to_select(cx));
        self.selected_image = None;
        self.selected_vector = None;
        self.image_pending = None;
        self.vector_pending = None;
        self.switch_tool(WorkMode::Read, ToolKind::Read, cx);
    }

    fn set_edit_tool(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.close_tools_popover(cx);
        if self.reader.read(cx).work_mode() == WorkMode::Edit {
            self.switch_tool(WorkMode::Read, ToolKind::Read, cx);
            return;
        }
        let selected = self.edit_toolbar.read(cx).selected();
        let tool = match selected {
            EditTool::Select => ToolKind::Read,
            EditTool::Text => ToolKind::Text,
            EditTool::Image => ToolKind::Image,
            EditTool::Link => ToolKind::Link,
        };
        self.switch_tool(WorkMode::Edit, tool, cx);
    }

    fn set_markup_tool(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.close_tools_popover(cx);
        // Toggle: tapping Markup while already in markup returns to Read,
        // matching Swift PDFWindowController.toggleMarkup.
        if self.reader.read(cx).work_mode() == WorkMode::Markup {
            self.markup_style = None;
            self.switch_tool(WorkMode::Read, ToolKind::Read, cx);
        } else {
            // Restore the toolbar's last tool, as Swift re-activates the
            // previously selected Markup tool controller.
            let selected = self.markup_toolbar.read(cx).selected();
            self.on_markup_tool_selected(selected, cx);
        }
    }

    /// Toolbar button event. Text-markup subtypes set `markup_style` and
    /// enter the select tool; drawing tools activate their view tool with
    /// Swift's default stroke/shape properties.
    fn on_markup_tool_selected(&mut self, tool: MarkupTool, cx: &mut Context<Self>) {
        if let Some(subtype) = tool.subtype() {
            let style = self.markup_toolbar.read(cx).style();
            self.markup_style = Some(MarkupStyle {
                subtype,
                color: style.color,
            });
            self.reader.update(cx, |reader, cx| {
                reader.set_markup_cursor(Some(subtype), style.color, cx)
            });
            self.switch_tool(WorkMode::Markup, ToolKind::TextSelect, cx);
            return;
        }
        self.markup_style = None;
        let cursor_color = self.markup_toolbar.read(cx).style().color;
        self.reader.update(cx, |reader, cx| {
            reader.set_markup_cursor(None, cursor_color, cx)
        });
        let kind = match tool {
            MarkupTool::Select => ToolKind::Read,
            MarkupTool::Hand => ToolKind::Hand,
            MarkupTool::StickyNote => ToolKind::StickyNote,
            MarkupTool::Pen => {
                self.reader.update(cx, |reader, cx| {
                    reader.set_draw_style((0.0, 0.0, 0.0), 1.0, 2.0, cx)
                });
                ToolKind::InkPen
            }
            MarkupTool::Highlighter => {
                self.reader.update(cx, |reader, cx| {
                    reader.set_draw_style((1.0, 0.84, 0.0), 0.5, 20.0, cx)
                });
                ToolKind::InkHighlighter
            }
            MarkupTool::Rectangle | MarkupTool::Circle | MarkupTool::Line | MarkupTool::Arrow => {
                self.reader.update(cx, |reader, cx| {
                    reader.set_draw_style((0.9, 0.2, 0.2), 1.0, 2.0, cx)
                });
                match tool {
                    MarkupTool::Rectangle => ToolKind::Rectangle,
                    MarkupTool::Circle => ToolKind::Circle,
                    MarkupTool::Line => ToolKind::Line,
                    _ => ToolKind::Arrow,
                }
            }
            MarkupTool::Eraser => ToolKind::Eraser,
            MarkupTool::Emoji => ToolKind::Stamp,
            _ => ToolKind::Read,
        };
        self.switch_tool(WorkMode::Markup, kind, cx);
    }

    /// Select a markup subtype from the Annotate menu. The toolbar is the
    /// single source of truth: selecting a tool emits `MarkupToolSelected`,
    /// whose subscriber sets `markup_style` and switches the view tool.
    pub fn apply_markup_from_menu(&mut self, subtype: MarkupSubtype, cx: &mut Context<Self>) {
        let tool = match subtype {
            MarkupSubtype::Highlight => MarkupTool::Highlight,
            MarkupSubtype::Underline => MarkupTool::Underline,
            MarkupSubtype::Strikeout => MarkupTool::Strikeout,
            MarkupSubtype::Squiggly => MarkupTool::Squiggly,
        };
        self.markup_toolbar
            .update(cx, |toolbar, cx| toolbar.select(tool, cx));
    }

    /// Swift `exitPagesModeIfNeeded`: Tools and every work-mode toggle leave
    /// the page organizer first so the document surface is interactive again.
    fn exit_pages_mode_if_needed(&mut self, cx: &mut Context<Self>) {
        if !self.pages_view_active || self.pages_closing {
            return;
        }
        // macOS keeps `isPagesViewVisible == true` until `playDismiss`
        // finishes, so the toolbar stays on while the grid flies out.
        self.pages_closing = true;
        self.pages_more_open = false;
        self.pages_drag = None;
        self.begin_pages_transition(PagesTransitionKind::Dismiss, cx);
        self.reader
            .update(cx, |reader, cx| reader.set_pages_view_active(false, cx));
        cx.notify();
    }

    fn set_pages_view(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.pages_view_active {
            if !self.pages_closing {
                self.exit_pages_mode_if_needed(cx);
            }
            return;
        }
        self.close_tools_popover(cx);
        // macOS `togglePages` leaves any active work mode before opening the
        // page organizer.
        if self.reader.read(cx).work_mode() != WorkMode::Read {
            self.switch_tool(WorkMode::Read, ToolKind::Read, cx);
        }
        // Pages is a workspace-wide overlay in macOS, not a centre-pane panel.
        self.pages_overlay_width = window.viewport_size().width;
        self.pages_viewport_height = window.viewport_size().height - TOOLBAR_HEIGHT;
        self.pages_view_active = true;
        self.pages_closing = false;
        self.pages_more_open = false;
        self.reader
            .update(cx, |reader, cx| reader.set_pages_view_active(true, cx));
        self.end_text_session(cx);
        self.cancel_link_edit(cx);
        self.fillsign_draft = None;
        self.active_form_field = None;
        self.actor.reset_form_focus();
        self.page_selection.clear();
        self.pages_error = None;
        self.center_pages_grid(cx);
        self.request_visible_pages_thumbnails(cx);
        self.begin_pages_transition(PagesTransitionKind::Show, cx);
        cx.notify();
    }

    /// `PagesViewController.calculateItemSize`: six fixed columns, 20pt gap,
    /// 40pt horizontal inset, page aspect plus the 30pt label strip.
    fn pages_grid_metrics(&self) -> (Pixels, Pixels) {
        let width = (self.pages_overlay_width.as_f32()
            - PAGES_INSET_X.as_f32() * 2.0
            - PAGES_GAP.as_f32() * (PAGES_COLUMNS as f32 - 1.0))
            .max(120.0);
        let item_width = width / PAGES_COLUMNS as f32;
        let item_height = item_width * PAGES_ASPECT + PAGES_LABEL_HEIGHT.as_f32();
        (px(item_width), px(item_height))
    }

    fn pages_thumbnail_rect(&self, index: usize, scroll_y: Pixels) -> Bounds<Pixels> {
        let (item_width, item_height) = self.pages_grid_metrics();
        let col = index % PAGES_COLUMNS;
        let row = index / PAGES_COLUMNS;
        Bounds {
            origin: point(
                px(PAGES_INSET_X.as_f32()
                    + col as f32 * (item_width.as_f32() + PAGES_GAP.as_f32())),
                px(PAGES_INSET_Y.as_f32()
                    + row as f32 * (item_height.as_f32() + PAGES_GAP.as_f32())
                    - scroll_y.as_f32()),
            ),
            size: size(item_width, px(item_width.as_f32() * PAGES_ASPECT)),
        }
    }

    /// Request thumbnails only for rows intersecting the Pages viewport.
    /// Rendering every page on entry was the second full-document LoadPage
    /// path; the grid now fills in as the user scrolls like macOS does.
    fn request_visible_pages_thumbnails(&mut self, cx: &mut Context<Self>) {
        let page_count = self.reader.read(cx).page_count();
        if page_count == 0 {
            return;
        }
        let (_, item_height) = self.pages_grid_metrics();
        let stride = (item_height + PAGES_GAP).as_f32();
        let top = (-self.pages_scroll_handle.offset().y.as_f32()).max(0.0);
        let bottom = top + self.pages_viewport_height.as_f32().max(0.0);
        let first_row = ((top - PAGES_INSET_Y.as_f32()) / stride).floor().max(0.0) as usize;
        let last_row = ((bottom - PAGES_INSET_Y.as_f32()) / stride).ceil().max(0.0) as usize;
        let last_row = last_row.min(page_count.div_ceil(PAGES_COLUMNS).saturating_sub(1));
        let first = first_row * PAGES_COLUMNS;
        let last = ((last_row + 1) * PAGES_COLUMNS).min(page_count);
        if first >= last {
            return;
        }
        self.navigation.update(cx, |navigation, cx| {
            for index in first..last {
                navigation.request_thumbnail(index, cx);
            }
        });
    }

    /// Page order shown while dragging: the source page is removed and
    /// inserted at the current target slot, so neighbouring pages shift just
    /// like macOS' collection view reorder preview.
    fn pages_display_order(&self, page_count: usize) -> Vec<usize> {
        let mut order: Vec<usize> = (0..page_count).collect();
        if let Some((source, target)) = self.pages_drag {
            if source < order.len() && target < order.len() {
                let page = order.remove(source);
                order.insert(target, page);
            }
        }
        order
    }

    /// Map the pointer position inside the grid to the target reorder slot.
    fn update_page_drag_from_point(
        &mut self,
        source: usize,
        position: Point<Pixels>,
        bounds: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let page_count = self.reader.read(cx).page_count();
        if page_count == 0 {
            return;
        }
        let (item_width, item_height) = self.pages_grid_metrics();
        let stride_x = (item_width + PAGES_GAP).as_f32();
        let stride_y = (item_height + PAGES_GAP).as_f32();
        let x = (position.x - bounds.origin.x).as_f32() - PAGES_INSET_X.as_f32();
        let y = (position.y - bounds.origin.y).as_f32() - PAGES_INSET_Y.as_f32();
        let col = (x / stride_x).floor().max(0.) as usize;
        let row = (y / stride_y).floor().max(0.) as usize;
        let target = (row * PAGES_COLUMNS + col).min(page_count - 1);
        if self.pages_drag != Some((source, target)) {
            self.pages_drag = Some((source, target));
            cx.notify();
        }
    }

    fn pages_content_height(&self, page_count: usize) -> Pixels {
        if page_count == 0 {
            return PAGES_INSET_Y * 2.0;
        }
        let (_, item_height) = self.pages_grid_metrics();
        let rows = page_count.div_ceil(PAGES_COLUMNS);
        px(PAGES_INSET_Y.as_f32() * 2.0
            + rows as f32 * item_height.as_f32()
            + rows.saturating_sub(1) as f32 * PAGES_GAP.as_f32())
    }

    /// `prepareTransition()` scrolls the current page to the grid centre before
    /// target frames are captured, otherwise the first page always appears to
    /// fly into a cell that is not actually on screen.
    fn center_pages_grid(&mut self, cx: &mut Context<Self>) {
        let page_count = self.reader.read(cx).page_count();
        if page_count == 0 {
            return;
        }
        let current = self.reader.read(cx).current_page().min(page_count - 1);
        let (_, item_height) = self.pages_grid_metrics();
        let row = current / PAGES_COLUMNS;
        let row_top =
            PAGES_INSET_Y.as_f32() + row as f32 * (item_height.as_f32() + PAGES_GAP.as_f32());
        // The toolbar floats above the collection view, exactly like macOS;
        // the collection still occupies the full workspace height.
        let viewport = self.pages_viewport_height.as_f32().max(1.0);
        let max_offset = (self.pages_content_height(page_count).as_f32() - viewport).max(0.0);
        let offset = (row_top + item_height.as_f32() * 0.5 - viewport * 0.5).clamp(0.0, max_offset);
        self.pages_scroll_handle
            .set_offset(point(px(0.), px(-offset)));
    }

    /// `PagesTransitionCoordinator.playShow/playDismiss`: the visible reader
    /// pages fly to/from their grid thumbnail frames while the grid fades.
    fn begin_pages_transition(&mut self, kind: PagesTransitionKind, cx: &mut Context<Self>) {
        let (mut sources, visible_bounds) = {
            let reader = self.reader.read(cx);
            (
                reader.visible_page_flight_sources(cx),
                reader.visible_page_bounds(),
            )
        };
        // Preview may still be in flight for a page; reuse the shared
        // navigation thumbnail cache rather than dropping its flight layer.
        {
            let navigation = self.navigation.read(cx);
            for (index, bounds) in visible_bounds {
                if sources.iter().any(|source| source.index == index) {
                    continue;
                }
                if let Some(image) = navigation.thumbnail_image(index) {
                    sources.push(PageFlightSource {
                        index,
                        image,
                        bounds,
                    });
                }
            }
        }
        let scroll_y = px(-self.pages_scroll_handle.offset().y.as_f32());
        // The flight overlay lives in `pdf-workspace`; the reader starts to the
        // right of the navigation sidebar.
        let source_x = if self.sidebar_open {
            self.sidebar_width
        } else {
            px(0.)
        };
        let flights: Vec<PagesFlight> = sources
            .into_iter()
            .map(|source| {
                let target = self.pages_thumbnail_rect(source.index, scroll_y);
                let source_bounds = Bounds {
                    origin: point(source.bounds.origin.x + source_x, source.bounds.origin.y),
                    size: source.bounds.size,
                };
                let (from, to) = match kind {
                    PagesTransitionKind::Show => (source_bounds, target),
                    PagesTransitionKind::Dismiss => (target, source_bounds),
                };
                PagesFlight {
                    index: source.index,
                    image: source.image,
                    from,
                    to,
                }
            })
            .collect();
        let duration = if flights.is_empty() {
            PAGES_BACKGROUND_FADE_DURATION
        } else {
            PAGES_FLIGHT_DURATION
        };
        self.pages_transition_token = self.pages_transition_token.wrapping_add(1);
        let token = self.pages_transition_token;
        let clear_after = duration
            + if flights.is_empty() {
                Duration::ZERO
            } else {
                PAGES_CROSSFADE_DURATION
            };
        self.pages_transition = Some(PagesTransition {
            token,
            kind,
            flights,
            duration,
        });

        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(clear_after).await;
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |this, cx| {
                    let dismissed = this.pages_transition.as_ref().is_some_and(|transition| {
                        transition.token == token && transition.kind == PagesTransitionKind::Dismiss
                    });
                    if this
                        .pages_transition
                        .as_ref()
                        .is_some_and(|transition| transition.token == token)
                    {
                        this.pages_transition = None;
                        if dismissed {
                            this.pages_view_active = false;
                            this.pages_closing = false;
                            this.page_selection.clear();
                            this.pages_drag = None;
                            this.pages_error = None;
                        }
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn perform_pages_toolbar_action(&mut self, action: PagesToolbarAction, cx: &mut Context<Self>) {
        self.pages_more_open = false;
        self.pages_error = None;
        match action {
            PagesToolbarAction::Rotate => self.rotate_selected_page(cx),
            PagesToolbarAction::Delete => self.delete_selected_page(cx),
            PagesToolbarAction::Exit => self.exit_pages_mode_if_needed(cx),
            PagesToolbarAction::Insert => self.insert_page_after_anchor(cx),
            PagesToolbarAction::Append => self.append_file_after_anchor(cx),
            PagesToolbarAction::Copy => self.copy_selected_pages(cx),
            PagesToolbarAction::Paste => self.paste_pages_after_anchor(cx),
            PagesToolbarAction::Extract => self.extract_selected_pages(cx),
        }
    }

    /// `BaseToolbarController.reflowToolbar`: collapse from the right until the
    /// natural width fits `view.bounds.width - toolbarMinSideMargin * 2`.
    fn pages_toolbar_visible_collapsible(&self) -> usize {
        let available =
            (self.pages_overlay_width.as_f32() - PAGES_TOOLBAR_MIN_SIDE_MARGIN * 2.0).max(0.0);
        let mut count = PagesToolbarAction::COLLAPSIBLE.len();
        while count > 0 && self.pages_toolbar_required_width(count) > available {
            count -= 1;
        }
        count
    }

    fn pages_toolbar_required_width(&self, visible_collapsible: usize) -> f32 {
        let mut widths: Vec<f32> = PagesToolbarAction::FIXED
            .iter()
            .map(|action| action.width())
            .collect();
        widths.extend(
            PagesToolbarAction::COLLAPSIBLE[..visible_collapsible]
                .iter()
                .map(|action| action.width()),
        );
        let collapsed = visible_collapsible < PagesToolbarAction::COLLAPSIBLE.len();
        if collapsed {
            widths.push(PAGES_TOOLBAR_MORE_WIDTH);
        }
        let gaps = PAGES_TOOLBAR_STACK_GAP * widths.len().saturating_sub(1) as f32;
        let pill_padding = PAGES_TOOLBAR_PILL_INSET.as_f32() * 2.0;
        widths.into_iter().sum::<f32>() + gaps + pill_padding
    }

    fn pages_toolbar_action_button(
        &self,
        action: PagesToolbarAction,
        enabled: bool,
        icon_color: Hsla,
        muted: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let label = tr(action.title_key()).into_owned();
        let hover_group: SharedString = format!("pages-toolbar-{}", action.id()).into();
        let text_color = if enabled { icon_color } else { muted };
        let button = div()
            .group(hover_group.clone())
            .id(action.id())
            .h_full()
            .px(px(6.))
            .flex()
            .items_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(enabled, |button| {
                button.cursor_pointer().on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.perform_pages_toolbar_action(action, cx)
                    }),
                )
            })
            .child(
                div()
                    .h(PAGES_TOOLBAR_WASH_HEIGHT)
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .pl(px(4.))
                    .pr(px(6.))
                    .rounded(PAGES_TOOLBAR_WASH_RADIUS)
                    .when(enabled, |wash| {
                        wash.group_hover(hover_group, |style| style.bg(PAGES_TOOLBAR_HOVER_BG))
                    })
                    .child(
                        svg()
                            .data(action.icon())
                            .size(PAGES_TOOLBAR_BUTTON_ICON)
                            .text_color(text_color),
                    )
                    .child(
                        div()
                            .text_size(PAGES_TOOLBAR_LABEL_SIZE)
                            .text_color(text_color)
                            .child(label.clone()),
                    ),
            );
        // Same arrow bubble as the window toolbar, centred on this button.
        button.tip_label(label, TipSide::Below)
    }

    fn pages_toolbar_more_button(
        &self,
        icon_color: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover_group: SharedString = "pages-toolbar-more".into();
        div()
            .group(hover_group.clone())
            .id("pages-toolbar-more")
            .h_full()
            .flex()
            .items_center()
            .child(
                div()
                    .id("pages-toolbar-more-wash")
                    .w(px(PAGES_TOOLBAR_MORE_WIDTH))
                    .h(px(PAGES_TOOLBAR_MORE_HEIGHT))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(PAGES_TOOLBAR_WASH_RADIUS)
                    .bg(if self.pages_more_open {
                        PAGES_TOOLBAR_HOVER_BG
                    } else {
                        PAGES_TOOLBAR_CLEAR_BG
                    })
                    .group_hover(hover_group, |style| style.bg(PAGES_TOOLBAR_HOVER_BG))
                    .cursor_pointer()
                    .tip_label(tr("toolbar.more").into_owned(), TipSide::Below)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pages_more_open = !this.pages_more_open;
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .data(PAGES_MORE_SVG)
                            .size(PAGES_TOOLBAR_MORE_ICON)
                            .text_color(icon_color),
                    ),
            )
    }

    fn pages_toolbar_more_menu(
        &self,
        dark: bool,
        selected_count: usize,
        has_clipboard: bool,
        icon_color: Hsla,
        muted: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let visible = self.pages_toolbar_visible_collapsible();
        menu_surface(
            div()
                .id("pages-toolbar-more-menu")
                .absolute()
                .top(px(46.))
                .right(px(0.))
                .min_w(px(168.))
                .p(px(4.))
                .flex()
                .flex_col(),
            dark,
            px(6.),
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .children(
            PagesToolbarAction::COLLAPSIBLE[visible..]
                .iter()
                .copied()
                .map(|action| {
                    let enabled = action.enabled(selected_count, has_clipboard);
                    let label = tr(action.title_key()).into_owned();
                    let text_color = if enabled { icon_color } else { muted };
                    div()
                        .id(ElementId::Name(
                            format!("pages-toolbar-more-{}", action.id()).into(),
                        ))
                        .h(px(28.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .rounded(px(4.))
                        .text_size(px(12.))
                        .text_color(text_color)
                        .when(enabled, |row| {
                            row.cursor_pointer()
                                .hover(|style| style.bg(PAGES_TOOLBAR_HOVER_BG))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.perform_pages_toolbar_action(action, cx);
                                }))
                        })
                        .child(
                            svg()
                                .data(action.icon())
                                .size(PAGES_TOOLBAR_BUTTON_ICON)
                                .text_color(text_color),
                        )
                        .child(label)
                }),
        )
    }

    /// Mirrors `PagesToolbarController`: a centered 42pt tertiary pill over the
    /// grid, with icon+title action buttons. Insert/Append/Rotate stay fixed;
    /// Copy/Paste/Extract/Delete/Exit collapse into More from the right.
    fn pages_toolbar(&self, dark: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let selected_count = self.page_selection.sorted_selected().len();
        // `PageClipboard` has not been ported; Paste therefore matches macOS's
        // disabled state when the clipboard is empty.
        let has_clipboard = !self.page_clipboard.is_empty() && self.page_clipboard_count > 0;
        let visible = self.pages_toolbar_visible_collapsible();
        let collapsed = visible < PagesToolbarAction::COLLAPSIBLE.len();
        let pill_bg = if dark { rgb(0x323232) } else { rgb(0xEFEFEF) };
        let icon_color: Hsla = if dark {
            rgb(0xFFFFFF).into()
        } else {
            rgb(0x000000).into()
        };
        let muted: Hsla = if dark {
            rgb(0x98989D).into()
        } else {
            rgb(0x8E8E93).into()
        };

        div()
            .id("pages-toolbar-overlay")
            .absolute()
            .top(PAGES_TOOLBAR_TOP_MARGIN)
            .left(PAGES_TOOLBAR_SIDE_MARGIN)
            .right(PAGES_TOOLBAR_SIDE_MARGIN)
            .h(PAGES_TOOLBAR_PILL_HEIGHT)
            .flex()
            .flex_row()
            .justify_center()
            .items_center()
            .child(
                div()
                    .id("pages-toolbar-pill")
                    .relative()
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .px(PAGES_TOOLBAR_PILL_INSET)
                    .rounded(px(10.))
                    .bg(pill_bg)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        if this.pages_more_open {
                            this.pages_more_open = false;
                            cx.notify();
                        }
                    }))
                    .children(PagesToolbarAction::FIXED.iter().copied().map(|action| {
                        self.pages_toolbar_action_button(
                            action,
                            action.enabled(selected_count, has_clipboard),
                            icon_color,
                            muted,
                            cx,
                        )
                    }))
                    .children(
                        PagesToolbarAction::COLLAPSIBLE[..visible]
                            .iter()
                            .copied()
                            .map(|action| {
                                self.pages_toolbar_action_button(
                                    action,
                                    action.enabled(selected_count, has_clipboard),
                                    icon_color,
                                    muted,
                                    cx,
                                )
                            }),
                    )
                    .when(collapsed, |pill| {
                        pill.child(self.pages_toolbar_more_button(icon_color, cx))
                    })
                    .when(self.pages_more_open && collapsed, |pill| {
                        pill.child(self.pages_toolbar_more_menu(
                            dark,
                            selected_count,
                            has_clipboard,
                            icon_color,
                            muted,
                            cx,
                        ))
                    }),
            )
    }

    fn selected_page_index(&self) -> Option<usize> {
        self.page_selection
            .last_selected()
            .or_else(|| self.page_selection.sorted_selected().first().copied())
    }

    /// macOS uses the first selected index as the insertion anchor, falling
    /// back to the last page when nothing is selected.
    fn pages_action_anchor(&self, cx: &mut Context<Self>) -> usize {
        let count = self.reader.read(cx).page_count();
        self.page_selection
            .last_selected()
            .or_else(|| self.page_selection.sorted_selected().first().copied())
            .unwrap_or(count.saturating_sub(1))
            .min(count.saturating_sub(1))
    }

    fn insert_page_after_anchor(&mut self, cx: &mut Context<Self>) {
        let anchor = self.pages_action_anchor(cx);
        let size = self
            .reader
            .read(cx)
            .page_size(anchor)
            .unwrap_or(arc_pdf_model::Size {
                width: 595.0,
                height: 842.0,
            });
        let actor = self.actor.clone();
        Self::spawn_actor_op(
            cx,
            async move {
                matches!(
                    actor
                        .insert_blank_page(anchor + 1, size.width, size.height)
                        .await,
                    Ok(Ok(_))
                )
            },
            move |window, ok, cx| {
                if ok {
                    window.page_selection.select_single(anchor + 1);
                    window.reload_page_structure(cx);
                } else {
                    window.set_pages_error("pageOperation.error.operationFailed", cx);
                }
            },
        );
    }

    fn append_file_after_anchor(&mut self, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("pages.filePanelTitle").into_owned().into()),
            extensions: Some(vec!["pdf".into()]),
        });
        let anchor = self.pages_action_anchor(cx);
        let actor = self.actor.clone();
        Self::spawn_actor_op(
            cx,
            async move {
                let Ok(Ok(Some(paths))) = prompt.await else {
                    return false;
                };
                let Some(path) = paths.into_iter().next() else {
                    return false;
                };
                matches!(actor.append_pages(path, anchor + 1).await, Ok(Ok(_)))
            },
            |window, ok, cx| {
                if ok {
                    window.reload_page_structure(cx);
                } else {
                    window.set_pages_error("pageOperation.error.operationFailed", cx);
                }
            },
        );
    }

    fn copy_selected_pages(&mut self, cx: &mut Context<Self>) {
        let indices = self.page_selection.sorted_selected();
        if indices.is_empty() {
            return;
        }
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = actor.export_pages(indices.clone()).await;
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| match result {
                    Ok(Ok(bytes)) => {
                        window.page_clipboard = bytes;
                        window.page_clipboard_count = indices.len();
                        cx.notify();
                    }
                    _ => window.set_pages_error("pageOperation.error.operationFailed", cx),
                });
            }
        })
        .detach();
    }

    fn paste_pages_after_anchor(&mut self, cx: &mut Context<Self>) {
        if self.page_clipboard.is_empty() || self.page_clipboard_count == 0 {
            return;
        }
        let anchor = self.pages_action_anchor(cx);
        let data = self.page_clipboard.clone();
        let count = self.page_clipboard_count;
        let actor = self.actor.clone();
        Self::spawn_actor_op(
            cx,
            async move {
                matches!(
                    actor.insert_pages_from_bytes(data, anchor + 1, count).await,
                    Ok(Ok(_))
                )
            },
            |window, ok, cx| {
                if ok {
                    window.reload_page_structure(cx);
                } else {
                    window.set_pages_error("pageOperation.error.operationFailed", cx);
                }
            },
        );
    }

    fn extract_selected_pages(&mut self, cx: &mut Context<Self>) {
        let indices = self.page_selection.sorted_selected();
        if indices.is_empty() {
            return;
        }
        let actor = self.actor.clone();
        let prompt = cx.prompt_for_new_path(std::path::Path::new("."), Some("pages.pdf"));
        Self::spawn_actor_op(
            cx,
            async move {
                let Ok(Ok(bytes)) = actor.export_pages(indices).await else {
                    return false;
                };
                let Ok(Ok(Some(path))) = prompt.await else {
                    return false;
                };
                std::fs::write(path, bytes).is_ok()
            },
            |window, ok, cx| {
                if !ok {
                    window.set_pages_error("pageOperation.error.operationFailed", cx);
                }
            },
        );
    }

    fn set_pages_error(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.pages_error = Some(tr(key).into_owned());
        cx.notify();
    }

    /// Rebuild the document after a structural page change, matching macOS's
    /// `.pagesStructureDidChange`: new page count, fresh thumbnails and a new
    /// generation so every tile is re-rendered.
    fn reload_page_structure(&mut self, cx: &mut Context<Self>) {
        self.reload_page_structure_with(None, cx);
    }

    /// A move only changes page order, not page pixels. Rekey the existing
    /// thumbnails instead of clearing them, which keeps the Pages grid stable
    /// after a drag instead of flashing every tile back to its placeholder.
    fn reload_page_structure_after_reorder(
        &mut self,
        from: usize,
        to: usize,
        cx: &mut Context<Self>,
    ) {
        self.reload_page_structure_with(Some((from, to)), cx);
    }

    fn reload_page_structure_with(
        &mut self,
        reorder: Option<(usize, usize)>,
        cx: &mut Context<Self>,
    ) {
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(info)) = actor.metadata().await else {
                return;
            };
            // metadata() already carries the live generation. edit_snapshot()
            // used to scan every page (and every annotation) just to read it.
            let generation = info.generation;
            let page_count = info.page_sizes.len();
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    let reader = window.reader.clone();
                    let sizes = info.page_sizes.clone();
                    reader.update(cx, |view, cx| {
                        view.set_document(sizes, cx);
                        view.set_content_generation(generation, cx);
                    });
                    if let Some((from, to)) = reorder {
                        window.navigation.update(cx, |navigation, cx| {
                            navigation.reload_after_page_move(&reader, from, to, cx);
                        });
                    } else {
                        window.navigation.update(cx, |navigation, cx| {
                            navigation.observe_pdf_view(&reader, cx);
                        });
                        window.request_visible_pages_thumbnails(cx);
                    }
                    window.page_selection.clamp(page_count);
                    window.pages_error = None;
                    let bookmark_page = reader.read(cx).current_page();
                    window.refresh_bookmark_state(bookmark_page, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn rotate_selected_page(&mut self, cx: &mut Context<Self>) {
        let indices = self.page_selection.sorted_selected();
        if indices.is_empty() {
            return;
        }
        let actor = self.actor.clone();
        Self::spawn_actor_op(
            cx,
            async move {
                let mut ok = false;
                for index in indices {
                    ok |= matches!(actor.rotate_page(index).await, Ok(Ok(true)));
                }
                ok
            },
            |window, ok, cx| {
                if ok {
                    window.reload_page_structure(cx);
                } else {
                    window.set_pages_error("pageOperation.error.operationFailed", cx);
                }
            },
        );
    }

    fn delete_selected_page(&mut self, cx: &mut Context<Self>) {
        let indices = self.page_selection.sorted_selected();
        let count = self.reader.read(cx).page_count();
        if indices.is_empty() || count <= indices.len() {
            self.set_pages_error("pageOperation.error.cannotDeleteAllPages", cx);
            return;
        }
        let actor = self.actor.clone();
        Self::spawn_actor_op(
            cx,
            async move {
                let mut ok = false;
                for index in indices.into_iter().rev() {
                    ok |= matches!(actor.delete_page(index).await, Ok(Ok(true)));
                }
                ok
            },
            |window, ok, cx| {
                if ok {
                    window.reload_page_structure(cx);
                } else {
                    window.set_pages_error("pageOperation.error.operationFailed", cx);
                }
            },
        );
    }

    fn commit_page_drag(&mut self, cx: &mut Context<Self>) {
        let Some((from, to)) = self.pages_drag.take() else {
            return;
        };
        cx.notify();
        if from == to {
            return;
        }
        let actor = self.actor.clone();
        Self::spawn_actor_op(
            cx,
            async move { matches!(actor.move_page(from, to).await, Ok(Ok(true))) },
            move |window, ok, cx| {
                if ok {
                    window.page_selection.select_single(to);
                    window.reload_page_structure_after_reorder(from, to, cx);
                } else {
                    window.set_pages_error("pageOperation.error.operationFailed", cx);
                }
            },
        );
    }

    fn move_selected_page(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(from) = self.selected_page_index() else {
            return;
        };
        let count = self.reader.read(cx).page_count();
        let to = from as isize + delta;
        if to < 0 || to as usize >= count {
            return;
        }
        let actor = self.actor.clone();
        Self::spawn_actor_op(
            cx,
            async move { matches!(actor.move_page(from, to as usize).await, Ok(Ok(true))) },
            move |window, ok, cx| {
                if ok {
                    window.page_selection.select_single(to as usize);
                    window.reload_page_structure_after_reorder(from, to as usize, cx);
                } else {
                    window.set_pages_error("pageOperation.error.operationFailed", cx);
                }
            },
        );
    }

    fn set_fillsign_tool(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.close_tools_popover(cx);
        if self.reader.read(cx).work_mode() == WorkMode::FillSign {
            self.switch_tool(WorkMode::Read, ToolKind::Read, cx);
            return;
        }
        // Swift recreates the toolbar with Selection active on every entry.
        self.fillsign_toolbar
            .update(cx, |toolbar, _| toolbar.reset_to_selection());
        let selected = self.fillsign_toolbar.read(cx).selected();
        self.switch_tool(WorkMode::FillSign, selected.view_tool(), cx);
    }

    /// Route a Fill & Sign gesture: form-field focus, content draft, or an
    /// inked signature committed on mouse-up.
    fn on_fillsign_action(&mut self, event: &FillSignActionRequested, cx: &mut Context<Self>) {
        if event.tool == ToolKind::Read {
            if event.phase == EditPhase::Down {
                self.begin_form_field(
                    arc_pdf_model::PageId(event.page as u32),
                    Vec2::new(event.x, event.y),
                    cx,
                );
            }
            return;
        }
        if event.tool == ToolKind::FillSignature {
            // Swift places the currently selected signature as an image
            // stamp; the library popover is the only way to create one.
            if event.phase == EditPhase::Down {
                let page = arc_pdf_model::PageId(event.page as u32);
                if let Some(edit) = self.signature_edit_at(page, event.x, event.y) {
                    self.commit_fillsign_edit(edit, cx);
                } else {
                    self.signature_popover_open = true;
                    cx.notify();
                }
            }
            return;
        }
        if event.phase != EditPhase::Down {
            return;
        }
        let Some(tool) = tool_for_kind(event.tool) else {
            return;
        };
        let page = arc_pdf_model::PageId(event.page as u32);
        if tool == arc_pdf_model::FillSignTool::Image {
            self.begin_fillsign_image(page, event.x, event.y, cx);
            return;
        }
        // Swift `contentBlocks`: text grows from one glyph, date is measured
        // after placement, check/cross/stamp are centred on the click.
        let (size, font_size) = match tool {
            arc_pdf_model::FillSignTool::Text => ((24.0, 28.0), 14.0),
            arc_pdf_model::FillSignTool::Date => ((140.0, 28.0), 14.0),
            arc_pdf_model::FillSignTool::Check | arc_pdf_model::FillSignTool::Cross => {
                ((24.0, 24.0), 12.0)
            }
            arc_pdf_model::FillSignTool::Stamp => ((180.0, 40.0), 14.0),
            arc_pdf_model::FillSignTool::Signature | arc_pdf_model::FillSignTool::Image => {
                ((120.0, 36.0), 16.0)
            }
        };
        let centered = matches!(
            tool,
            arc_pdf_model::FillSignTool::Check
                | arc_pdf_model::FillSignTool::Cross
                | arc_pdf_model::FillSignTool::Stamp
        );
        let origin_x = if centered {
            event.x - size.0 / 2.0
        } else {
            event.x
        };
        let origin_y = event.y - size.1 / 2.0;
        let text = match tool {
            arc_pdf_model::FillSignTool::Date => today_string(),
            other => other.default_text().to_string(),
        };
        self.fillsign_font_size = font_size;
        self.fillsign_draft = Some(FillSignDraft {
            tool,
            page,
            rect: Rect::new(origin_x, origin_y, size.0, size.1),

            text,
        });
        cx.notify();
    }

    /// Swift `.image`: clicking the page opens NSOpenPanel, then the chosen
    /// image is embedded as a Stamp with `/Name=/Image Stamp`.
    fn begin_fillsign_image(
        &mut self,
        page: arc_pdf_model::PageId,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose an image".into()),
            extensions: Some(vec!["png".into(), "jpg".into(), "jpeg".into()]),
        });
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(paths))) = prompt.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let Ok(bytes) = std::fs::read(&path) else {
                return;
            };
            let (image_width, image_height) = image::load_from_memory(&bytes)
                .map(|image| image.to_rgba8().dimensions())
                .unwrap_or((120, 120));
            let longest = image_width.max(image_height).max(1) as f32;
            let scale = (120.0_f32 / longest).min(1.0_f32);
            let size = (image_width as f32 * scale, image_height as f32 * scale);
            let edit = arc_pdf_model::FillSignEdit {
                page,
                tool: arc_pdf_model::FillSignTool::Image,
                rect: Rect::new(x - size.0 / 2.0, y - size.1 / 2.0, size.0, size.1),
                text: String::new(),
                points: Vec::new(),
                color: (0.0, 0.0, 0.0),
                font_size: 0.0,
                image_bytes: Some(bytes),
            };
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    window.commit_fillsign_edit(edit, cx);
                });
            }
        })
        .detach();
    }

    fn begin_form_field(
        &mut self,
        page: arc_pdf_model::PageId,
        point: Vec2,
        cx: &mut Context<Self>,
    ) {
        let actor = self.actor.clone();
        Self::spawn_actor_op(
            cx,
            async move {
                match actor.form_field_at(page, point).await {
                    Ok(Ok(Some(info))) => Some(info),
                    _ => None,
                }
            },
            move |window, info, cx| {
                let Some(info) = info else {
                    return;
                };
                window.active_form_field = Some(FormFieldFocus {
                    page,
                    point,
                    value: info.value,
                    rect: info.rect,
                });
                cx.notify();
            },
        );
    }

    /// Write the focused widget's current value through the PDFium bridge.
    fn commit_form_field(&mut self, cx: &mut Context<Self>) {
        let Some(field) = self.active_form_field.clone() else {
            return;
        };
        let actor = self.actor.clone();
        Self::spawn_actor_op(
            cx,
            async move {
                let Ok(Ok(_)) = actor
                    .set_form_field_value(field.page, field.point, field.value.clone())
                    .await
                else {
                    return None;
                };
                Some(actor.edit_snapshot().await.ok().and_then(Result::ok))
            },
            |window, result, cx| {
                let Some(snapshot) = result else {
                    return;
                };
                if let Some(snapshot) = snapshot {
                    window.reader.update(cx, |reader, cx| {
                        reader.set_content_generation(snapshot.content_generation, cx);
                    });
                }
                cx.notify();
            },
        );
    }

    /// Write one committed Fill & Sign edit through the actor, then refresh the
    /// generation snapshot so tiles and annotation layers repaint.
    fn commit_fillsign_edit(&mut self, edit: arc_pdf_model::FillSignEdit, cx: &mut Context<Self>) {
        let actor = self.actor.clone();
        Self::spawn_actor_op(
            cx,
            async move {
                let Ok(Ok(Some(_))) = actor.create_fill_sign(edit).await else {
                    return None;
                };
                Some(actor.edit_snapshot().await.ok().and_then(Result::ok))
            },
            |window, result, cx| {
                let Some(snapshot) = result else {
                    return;
                };
                window.fillsign_draft = None;
                window.active_form_field = None;
                if let Some(snapshot) = snapshot {
                    window.reader.update(cx, |reader, cx| {
                        reader.set_content_generation(snapshot.content_generation, cx);
                    });
                    window.can_undo = snapshot.can_undo;
                    window.can_redo = snapshot.can_redo;
                }
                cx.notify();
            },
        );
    }

    fn toggle_title_menu(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.close_tools_popover(cx);
        self.title_menu_open = !self.title_menu_open;
        cx.notify();
    }

    // --- Right-click context menu -----------------------------------------

    fn open_context_menu(&mut self, position: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        self.close_annotation_panel(cx);
        self.close_tools_popover(cx);
        self.title_menu_open = false;
        // Swift shows only the single-selection text group when the hit point
        // lies inside the selection rect. We approximate with "has selection".
        let state = crate::context_menu::ContextMenuState {
            selected_text: self.selection_text.clone(),
            has_document_url: true,
            single_page: true,
            two_pages: false,
        };
        self.context_menu = Some((position, state));
        cx.notify();
    }

    fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            cx.notify();
        }
    }

    fn handle_context_menu_action(
        &mut self,
        id: &'static str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.selection_text.clone();
        self.close_context_menu(cx);
        match id {
            "context-lookup" =>
            {
                #[cfg(target_os = "macos")]
                if let Some(text) = text {
                    crate::platform::native_lookup(&text);
                }
            }
            "context-translate" =>
            {
                #[cfg(target_os = "macos")]
                if let Some(text) = text {
                    crate::platform::native_translate(&text);
                }
            }
            "context-search" => {
                if let Some(text) = text {
                    crate::context_menu::open_web_search(&text);
                }
            }
            "context-copy" => {
                if let Some(text) = text {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
                }
            }
            "context-fit-page" => {
                self.reader.update(cx, |reader, cx| reader.set_fit_page(cx));
            }
            "context-fit-width" => {
                self.reader
                    .update(cx, |reader, cx| reader.set_fit_width(cx));
            }
            "context-print" => {
                #[cfg(target_os = "macos")]
                crate::platform::native_print();
            }
            "context-finder" => {
                #[cfg(target_os = "macos")]
                crate::platform::native_show_in_finder(&self.path);
            }
            "context-share" => {
                #[cfg(target_os = "macos")]
                crate::platform::native_share(&self.path, _window);
            }
            "context-single-page" | "context-two-pages" => {
                // Layout mode is not implemented in the Rust port yet.
            }
            _ => {}
        }
    }

    /// Commit any still-active session without writing. Used before tool
    /// changes and when the view leaves the work area.
    pub fn commit_active_sessions(&mut self, cx: &mut Context<Self>) {
        let sessions = self.reader.update(cx, |reader, _| {
            std::mem::take(&mut reader.active_sessions_for_commit())
        });
        let actor = self.actor.clone();
        cx.spawn(async move |_, _| {
            for (id, command) in sessions {
                let _ = actor.commit_session(id, command).await;
            }
        })
        .detach();
    }

    pub fn set_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.path = path.clone();
        let actor = self.actor.clone();
        cx.spawn(async move |_cx, _| {
            actor.open(path).await.ok();
        })
        .detach();
        cx.notify();
    }

    /// Open or close the right inspector with the same ease-out slide used by
    /// the left sidebar (macOS `showInspectorPanel` / `hideInspectorPanel`).
    /// macOS `showPanel(type:context:)` + `showInspectorPanel()`: opening a
    /// different type rebuilds the panel; the same type simply refreshes it.
    fn show_inspector_panel(&mut self, panel: InspectorPanel, cx: &mut Context<Self>) {
        self.inspector_panel = Some(panel);
        self.inspector_dimmed = false;
        self.set_inspector_open(true, cx);
        cx.notify();
    }

    /// macOS `hideFormatPanel` on session end: keep the split and the panel
    /// type, but grey the contents out until another element is selected.
    fn gray_inspector_panel(&mut self, cx: &mut Context<Self>) {
        if self.inspector_panel.is_some() && !self.inspector_dimmed {
            self.inspector_dimmed = true;
            cx.notify();
        }
    }

    /// macOS `hidePanel` on leaving Edit: clear content, leaving the split to
    /// `set_inspector_open(false)`.
    fn clear_inspector_panel(&mut self, cx: &mut Context<Self>) {
        if self.inspector_panel.is_some() || self.inspector_dimmed {
            self.inspector_panel = None;
            self.inspector_dimmed = false;
            cx.notify();
        }
    }

    fn set_inspector_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.inspector_open == open {
            return;
        }
        self.inspector_open = open;
        let target = if open { self.inspector_width } else { px(0.) };
        if cx.reduce_motion() {
            self.inspector_visible_width = target;
            self.inspector_anim = None;
        } else {
            self.inspector_anim = Some(PaneAnimation {
                from: self.inspector_visible_width,
                to: target,
                started: Instant::now(),
            });
        }
        cx.notify();
    }

    fn toggle_sidebar(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.close_tools_popover(cx);
        self.close_context_menu(cx);
        self.sidebar_open = !self.sidebar_open;
        let target = if self.sidebar_open {
            self.sidebar_restored_width
        } else {
            if self.sidebar_width > px(0.) {
                self.sidebar_restored_width = self.sidebar_width;
            }
            px(0.)
        };
        crate::settings::set_pdf_sidebar(self.sidebar_open, self.sidebar_restored_width.into());
        if cx.reduce_motion() {
            self.sidebar_width = target;
            self.sidebar_anim = None;
        } else {
            self.sidebar_anim = Some(PaneAnimation {
                from: self.sidebar_width,
                to: target,
                started: Instant::now(),
            });
        }
        cx.notify();
    }

    /// Prefetch all page text from the PDF actor so AI read-only tools can
    /// answer without blocking the UI thread.
    fn prefetch_ai_page_texts(&mut self, cx: &mut Context<Self>) {
        let actor = self.actor.clone();
        let page_count = self.reader.read(cx).page_count();
        let texts = self.ai_page_texts.clone();
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let mut all = Vec::with_capacity(page_count);
            for page in 0..page_count {
                match actor.extract_text(arc_pdf_model::PageId(page as u32)).await {
                    Ok(Ok(model)) => {
                        let text: String = model
                            .characters
                            .iter()
                            .map(|c| c.semantic_text.as_str())
                            .collect();
                        all.push(text);
                    }
                    _ => all.push(String::new()),
                }
            }
            if let Ok(mut guard) = texts.write() {
                *guard = all;
            }
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// Mirrors macOS `toggleAIPanel` (PDFWindowController.swift:600-618):
    /// if AI is visible, collapse the sidebar; otherwise switch the sidebar
    /// to AI mode, set the document and expand it.
    fn toggle_ai_panel(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.close_tools_popover(cx);
        self.close_context_menu(cx);
        if self.sidebar_open && self.sidebar_mode == SidebarMode::AiChat {
            // Collapse.
            self.sidebar_open = false;
            self.sidebar_restored_width = self.sidebar_width.max(px(1.));
            let target = px(0.);
            crate::settings::set_pdf_sidebar(false, self.sidebar_restored_width.into());
            self.sidebar_anim = Some(PaneAnimation {
                from: self.sidebar_width,
                to: target,
                started: Instant::now(),
            });
        } else {
            // Switch to AI mode and expand.
            self.sidebar_mode = SidebarMode::AiChat;
            let document_id = self.path.to_string_lossy().to_string();
            self.ai_panel
                .update(cx, |panel, cx| panel.set_document(document_id, cx));
            self.prefetch_ai_page_texts(cx);
            self.sidebar_open = true;
            let target = self.sidebar_restored_width.max(px(300.));
            self.sidebar_width = target;
            self.sidebar_anim = None;
            crate::settings::set_pdf_sidebar(true, target.into());
        }
        cx.notify();
    }

    fn pane(
        &self,
        drag: PaneDrag,
        label: &str,
        width: Pixels,
        open: bool,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let detail = if drag == PaneDrag::Inspector {
            self.selected_annotation
                .map(|selection| {
                    format!("Annotation p.{} #{}", selection.page.0 + 1, selection.index)
                })
                .unwrap_or_else(|| label.to_string())
        } else {
            label.to_string()
        };
        let pane = div()
            .relative()
            .h_full()
            .w(width)
            .flex_shrink_0()
            // Transparent over the native glass so the material shows through,
            // like the left sidebar. Width is now constrained by the center
            // column, so the glass sits behind the inspector's controls.
            .bg(
                if drag == PaneDrag::Inspector && crate::platform::NativeSidebarGlass::supported() {
                    hsla(0.0, 0.0, 0.0, 0.0)
                } else if drag == PaneDrag::Inspector {
                    hsla(0.0, 0.0, 0.11, 0.96)
                } else {
                    hsla(0.0, 0.0, 0.13, 0.96)
                },
            )
            .child(
                if let (PaneDrag::Inspector, Some(panel)) = (drag, self.inspector_panel) {
                    self.render_inspector_panel(panel, self.inspector_dimmed, dark, cx)
                } else {
                    div()
                        .p(px(12.))
                        .text_sm()
                        .text_color(rgb(0x99_999999))
                        .child(detail)
                        .into_any_element()
                },
            );
        if open {
            pane.into_any_element()
        } else {
            div().w(px(0.)).h_full().into_any_element()
        }
    }

    fn fillsign_draft_panel(&self) -> Option<AnyElement> {
        let draft = self.fillsign_draft.as_ref()?;
        Some(
            floating_panel("pdf-fillsign-draft-panel", rgb(0x44_888888), px(420.))
                .child(floating_panel_header(format!(
                    "{} · p.{}",
                    draft.tool.label(),
                    draft.page.0 + 1
                )))
                .child(floating_panel_value({
                    let mut value = draft.text.clone();
                    if let Some(marked) = self.marked_text.as_ref() {
                        value.push_str(marked);
                    }
                    if value.is_empty() {
                        "Type content…".to_string()
                    } else {
                        value
                    }
                }))
                .child(floating_panel_hint("Type · Enter places · Esc cancels"))
                .into_any_element(),
        )
    }

    fn form_field_panel(&self) -> Option<AnyElement> {
        let field = self.active_form_field.as_ref()?;
        Some(
            floating_panel("pdf-form-field-panel", rgb(0x44_3b82f6), px(420.))
                .child(floating_panel_header(format!(
                    "Form field · p.{} · {:.0}×{:.0}",
                    field.page.0 + 1,
                    field.rect.size.width,
                    field.rect.size.height
                )))
                .child(floating_panel_value(if field.value.is_empty() {
                    "Type to fill…".to_string()
                } else {
                    field.value.clone()
                }))
                .child(floating_panel_hint(
                    "Type fills live · Enter commits · Esc ends",
                ))
                .into_any_element(),
        )
    }

    /// Page organizer overlay. Mirrors macOS `PagesViewController`: single /
    /// Command / Shift selection plus the kernel-backed rotate, delete and
    /// move operations. It is modal to the document view but not a WorkMode.
    fn pages_panel(&self, dark: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dismissing = self
            .pages_transition
            .as_ref()
            .is_some_and(|transition| transition.kind == PagesTransitionKind::Dismiss);
        if !self.pages_view_active && !dismissing {
            return None;
        }
        let page_count = self.reader.read(cx).page_count();
        let navigation = self.navigation.read(cx);
        let (item_width, item_height) = self.pages_grid_metrics();
        let thumbnail_height = px(item_width.as_f32() * PAGES_ASPECT);
        let content_width = (self.pages_overlay_width - PAGES_INSET_X * 2.0).max(px(0.));
        let content_height = self.pages_content_height(page_count);
        let accent: Hsla = rgb(0x0A84FF).into();
        let fg: Hsla = if dark {
            rgb(0xF5F5F7).into()
        } else {
            rgb(0x1D1D1F).into()
        };
        let muted: Hsla = if dark {
            rgb(0x98989D).into()
        } else {
            rgb(0x6E6E73).into()
        };
        let mut grid = div()
            .id("pages-grid")
            .relative()
            .w(content_width)
            .h(content_height);
        let display_order = self.pages_display_order(page_count);
        for (slot, &page_index) in display_order.iter().enumerate() {
            let selected = self.page_selection.is_selected(page_index);
            let thumbnail = navigation.thumbnail_image(page_index);
            let border_image = thumbnail.clone();
            let col = slot % PAGES_COLUMNS;
            let row = slot / PAGES_COLUMNS;
            let left =
                PAGES_INSET_X.as_f32() + col as f32 * (item_width.as_f32() + PAGES_GAP.as_f32());
            let top =
                PAGES_INSET_Y.as_f32() + row as f32 * (item_height.as_f32() + PAGES_GAP.as_f32());
            let original_col = page_index % PAGES_COLUMNS;
            let original_row = page_index / PAGES_COLUMNS;
            let original_left = px(PAGES_INSET_X.as_f32()
                + original_col as f32 * (item_width.as_f32() + PAGES_GAP.as_f32()));
            let original_top = px(PAGES_INSET_Y.as_f32()
                + original_row as f32 * (item_height.as_f32() + PAGES_GAP.as_f32()));
            let dragging_source = self
                .pages_drag
                .is_some_and(|(source, _)| source == page_index);
            grid = grid.child(
                div()
                    .id(("pages-page", page_index))
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(item_width)
                    .h(item_height)
                    .flex()
                    .flex_col()
                    .items_center()
                    .cursor_pointer()
                    .opacity(if dragging_source { 0.35 } else { 1.0 })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |window, event: &MouseDownEvent, _, cx| {
                            if event.modifiers.platform {
                                window.page_selection.toggle(page_index);
                            } else if event.modifiers.shift {
                                let anchor =
                                    window.page_selection.last_selected().unwrap_or(page_index);
                                window.page_selection.select_range(anchor, page_index);
                            } else {
                                window.page_selection.select_single(page_index);
                            }
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .on_drag(page_index, {
                        let ghost = thumbnail.clone();
                        move |_, _, _, cx| {
                            cx.new(|_| PagesDragPreview {
                                image: ghost.clone(),
                                width: item_width,
                                height: thumbnail_height,
                            })
                        }
                    })
                    .child(
                        div()
                            .w(item_width)
                            .h(thumbnail_height)
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .bg(if dark { rgb(0x2C2C2E) } else { rgb(0xFFFFFF) })
                            .shadow(small_shadow())
                            .child(if let Some(image) = thumbnail {
                                img(ImageSource::Render(image))
                                    .w_full()
                                    .h_full()
                                    .object_fit(ObjectFit::Contain)
                                    .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap(px(4.))
                                    .text_size(px(11.))
                                    .text_color(muted)
                                    .child(format!("{}", page_index + 1))
                                    .child(tr("pages.title").into_owned())
                                    .into_any_element()
                            })
                            .when(selected, {
                                let image = border_image.clone();
                                move |d| {
                                    d.child(
                                        canvas(
                                            |_, _, _| {},
                                            move |bounds, _, window, _| {
                                                paint_pages_selection(
                                                    bounds,
                                                    image.as_ref(),
                                                    accent,
                                                    window,
                                                );
                                            },
                                        )
                                        .absolute()
                                        .inset(px(0.)),
                                    )
                                }
                            }),
                    )
                    .child(
                        div()
                            .h(PAGES_LABEL_HEIGHT)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(13.))
                            .text_color(if selected { fg } else { muted })
                            .child(format!("{}", page_index + 1)),
                    )
                    .with_spring(
                        ("pages-page-shift", page_index),
                        SpringAnimation::new(PAGES_REORDER_SPRING)
                            .to(1.0_f32)
                            .from(0.0_f32),
                        move |tile, delta| {
                            let animated_left =
                                original_left.as_f32() + (left - original_left.as_f32()) * delta;
                            let animated_top =
                                original_top.as_f32() + (top - original_top.as_f32()) * delta;
                            tile.left(px(animated_left)).top(px(animated_top))
                        },
                    ),
            );
        }
        grid = grid.on_drag_move::<usize>(cx.listener(
            |window, event: &DragMoveEvent<usize>, _, cx| {
                if let Some(source) = event.dragged_item().downcast_ref::<usize>() {
                    window.update_page_drag_from_point(
                        *source,
                        event.event.position,
                        event.bounds,
                        cx,
                    );
                }
            },
        ));

        let fade = self
            .pages_transition
            .as_ref()
            .map(|transition| (transition.kind, transition.duration));
        let panel = div()
            .id("pages-panel-overlay")
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .bg(pages_background(dark))
            .text_color(fg)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|window, _, _, cx| {
                    if window.pages_drag.is_some() {
                        window.commit_page_drag(cx);
                    }
                    cx.stop_propagation();
                }),
            )
            .on_drop::<usize>(cx.listener(|window, _, _, cx| {
                window.commit_page_drag(cx);
            }))
            .when(self.pages_error.is_some(), |panel| {
                panel.child(
                    div()
                        .absolute()
                        .top(px(60.))
                        .left(px(0.))
                        .right(px(0.))
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(px(12.))
                                .py(px(6.))
                                .rounded(px(6.))
                                .bg(if dark { rgb(0x3A1E1E) } else { rgb(0xFDECEC) })
                                .text_size(px(12.))
                                .text_color(rgb(0xFF6B6B))
                                .child(self.pages_error.clone().unwrap_or_default()),
                        ),
                )
            })
            .child(
                div()
                    .id("pages-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.pages_scroll_handle)
                    .on_scroll(cx.listener(|window, _, _, cx| {
                        window.request_visible_pages_thumbnails(cx);
                    }))
                    .child(grid),
            )
            .child(self.pages_toolbar(dark, cx));

        let panel = if let Some((kind, duration)) = fade {
            let id = match kind {
                PagesTransitionKind::Show => "pages-fade-show",
                PagesTransitionKind::Dismiss => "pages-fade-dismiss",
            };
            panel
                .with_animation(
                    id,
                    Animation::new(duration).with_easing(ease_in_out),
                    move |panel, delta| {
                        let opacity = match kind {
                            PagesTransitionKind::Show => delta,
                            PagesTransitionKind::Dismiss => 1.0 - delta,
                        };
                        panel.opacity(opacity)
                    },
                )
                .into_any_element()
        } else {
            panel.into_any_element()
        };

        Some(panel)
    }

    fn pages_transition_overlay(&self) -> Option<AnyElement> {
        let transition = self.pages_transition.as_ref()?;
        if transition.flights.is_empty() {
            return None;
        }
        let mut overlay = div().id("pages-transition-overlay").absolute().inset_0();
        for flight in &transition.flights {
            let from = flight.from;
            let to = flight.to;
            let image = flight.image.clone();
            overlay = overlay.child(
                div()
                    .id(("pages-flight", flight.index))
                    .absolute()
                    .rounded(px(4.))
                    .shadow(small_shadow())
                    .with_animations(
                        ("pages-flight-anim", flight.index),
                        vec![
                            Animation::new(PAGES_FLIGHT_DURATION).with_easing(ease_in_out),
                            Animation::new(PAGES_CROSSFADE_DURATION),
                        ],
                        move |element, stage, delta| {
                            if stage == 0 {
                                element
                                    .left(px(from.origin.x.as_f32()
                                        + (to.origin.x.as_f32() - from.origin.x.as_f32()) * delta))
                                    .top(px(from.origin.y.as_f32()
                                        + (to.origin.y.as_f32() - from.origin.y.as_f32()) * delta))
                                    .w(px(from.size.width.as_f32()
                                        + (to.size.width.as_f32() - from.size.width.as_f32())
                                            * delta))
                                    .h(px(from.size.height.as_f32()
                                        + (to.size.height.as_f32() - from.size.height.as_f32())
                                            * delta))
                                    .opacity(1.0)
                            } else {
                                element
                                    .left(to.origin.x)
                                    .top(to.origin.y)
                                    .w(to.size.width)
                                    .h(to.size.height)
                                    .opacity(1.0 - delta)
                            }
                        },
                    )
                    .child(
                        img(ImageSource::Render(image))
                            .w_full()
                            .h_full()
                            .object_fit(ObjectFit::Contain),
                    ),
            );
        }
        Some(overlay.into_any_element())
    }

    fn overlay(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let _drag = self.sidebar_drag?;
        let viewport = window.viewport_size();
        let max_center = (viewport.width - PDF_CENTER_MIN).max(px(0.));
        Some(
            div()
                .absolute()
                .inset(px(0.))
                .occlude()
                .cursor_col_resize()
                .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                    let Some(drag) = this.sidebar_drag else {
                        return;
                    };
                    let width = match drag {
                        PaneDrag::Sidebar => event.position.x,
                        PaneDrag::Inspector => viewport.width - event.position.x,
                    };
                    let max = max_center.min(match drag {
                        PaneDrag::Sidebar => PDF_SIDEBAR_MAX,
                        PaneDrag::Inspector => PDF_INSPECTOR_MAX,
                    });
                    let min = match drag {
                        PaneDrag::Sidebar => PDF_SIDEBAR_MIN,
                        PaneDrag::Inspector => PDF_INSPECTOR_MIN,
                    };
                    let width = width.clamp(min, max.max(min));
                    match drag {
                        PaneDrag::Sidebar => {
                            this.sidebar_width = width;
                            this.sidebar_restored_width = width;
                            crate::settings::set_pdf_sidebar(this.sidebar_open, width.into());
                        }
                        PaneDrag::Inspector => {
                            this.inspector_width = width;
                            crate::settings::set_pdf_inspector_width(width.into());
                        }
                    }
                    cx.notify();
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.sidebar_drag = None;
                        cx.notify();
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.sidebar_drag = None;
                        cx.notify();
                    }),
                )
                .into_any_element(),
        )
    }

    /// Header over the sidebar: owns the traffic-light clearance while the
    /// sidebar is open, and pins Sidebar/AI to its right edge like macOS Notes
    /// (quiet-md's `sidebar_header` model).
    fn render_sidebar_header(&self, dark: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let icon_color: Hsla = if dark {
            rgb(0xE7E7E7).into()
        } else {
            rgb(0x1D1D1F).into()
        };
        div()
            .w(self.sidebar_width)
            .h_full()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(TRAFFIC_LIGHTS_W)
            .pr(px(10.))
            .child(div().flex_1())
            .child(
                toolbar_icon_button("pdf-sidebar-collapse", PDF_SIDEBAR_SVG, dark, icon_color)
                    .tip("Hide sidebar", Some("⌘ + ⌥ + B"))
                    .no_drag()
                    .on_click(cx.listener(Self::toggle_sidebar)),
            )
            .child(
                toolbar_icon_button("pdf-ai", PDF_AI_SVG, dark, icon_color)
                    .tip("Toggle AI Chat", None)
                    .no_drag()
                    .on_click(cx.listener(Self::toggle_ai_panel)),
            )
    }

    /// Document toolbar, matching Swift's default item order:
    /// Sidebar/AI | separator | Home/Title | Markup/Edit/FillSign/Pages/Tools | Share.
    fn render_toolbar(&self, dark: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let icon_color: Hsla = if dark {
            rgb(0xE7E7E7).into()
        } else {
            rgb(0x1D1D1F).into()
        };
        let muted: Hsla = if dark {
            rgb(0x98989D).into()
        } else {
            rgb(0x6E6E73).into()
        };
        let title = self
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Untitled")
            .to_string();
        let status = match &self.save_status {
            SaveStatus::Idle => String::new(),
            SaveStatus::Saving => "Saving…".to_string(),
            SaveStatus::Saved(count) => format!("Saved ({count} sessions)"),
            SaveStatus::Failed(error) => format!("Save failed: {error}"),
        };
        let finder_path = self.path.clone();
        let menu_row = |id: &'static str, label: String| {
            div()
                .id(ElementId::Name(id.into()))
                .h(px(26.))
                .flex()
                .items_center()
                .px(px(8.))
                .rounded(px(4.))
                .cursor_pointer()
                .text_size(px(13.))
                .hover(|d| d.bg(hsla(0., 0., 0., 0.06)))
                .child(label)
        };

        div()
            .h_full()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(if self.sidebar_open {
                HEADER_CONTENT_INSET
            } else {
                TRAFFIC_LIGHTS_W
            })
            .pr(px(10.))
            .text_color(icon_color)
            .when(!self.sidebar_open, |d| {
                d.child(
                    toolbar_icon_button("pdf-sidebar-toggle", PDF_SIDEBAR_SVG, dark, icon_color)
                        .tip("Toggle Navigator", Some("⌘ + ⌥ + B"))
                        .no_drag()
                        .on_click(cx.listener(Self::toggle_sidebar)),
                )
                .child(
                    toolbar_icon_button("pdf-ai", PDF_AI_SVG, dark, icon_color)
                        .tip("Toggle AI Chat", None)
                        .no_drag()
                        .on_click(cx.listener(Self::toggle_ai_panel)),
                )
            })
            .child(
                toolbar_icon_button("pdf-home", PDF_HOME_SVG, dark, icon_color)
                    .tip("Show Library", None)
                    .no_drag()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_tools_popover(cx);
                        // Home opens the library above this PDF window; the
                        // PDF stays open underneath.
                        cx.spawn(async move |_, cx| {
                            cx.update(crate::open_library_window);
                        })
                        .detach();
                    })),
            )
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .id("pdf-title")
                            .h(px(30.))
                            .max_w(px(280.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .px(px(8.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|d| d.bg(hsla(0., 0., 0., 0.05)))
                            .no_drag()
                            .on_click(cx.listener(Self::toggle_title_menu))
                            .child(
                                div()
                                    .max_w(px(240.))
                                    .truncate()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                svg()
                                    .data(PDF_CHEVRON_SVG)
                                    .size(px(8.))
                                    .text_color(icon_color),
                            ),
                    )
                    .when(self.title_menu_open, |d| {
                        d.child(deferred(
                            div()
                                .id("pdf-title-dismiss")
                                .absolute()
                                .top(px(0.))
                                .left(px(0.))
                                .size(px(0.))
                                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                    if this.title_menu_open {
                                        this.title_menu_open = false;
                                        cx.notify();
                                    }
                                })),
                        ))
                        .child(
                            menu_surface(
                                div()
                                    .id("pdf-title-menu")
                                    .absolute()
                                    .top(px(32.))
                                    .left(px(0.))
                                    .w(px(190.))
                                    .flex()
                                    .flex_col()
                                    .p(px(4.)),
                                dark,
                                px(6.),
                            )
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .when(!status.is_empty(), |d| {
                                d.child(
                                    div()
                                        .px(px(8.))
                                        .py(px(4.))
                                        .text_xs()
                                        .text_color(muted)
                                        .child(status),
                                )
                            })
                            .child(
                                menu_row("pdf-title-finder", "Show in Finder".to_string())
                                    .no_drag()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.title_menu_open = false;
                                        let dir = finder_path.parent().unwrap_or(&finder_path);
                                        cx.open_url(&format!("file://{}", dir.display()));
                                        cx.notify();
                                    })),
                            )
                            .child(
                                menu_row("pdf-title-save", "Save".to_string())
                                    .no_drag()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.title_menu_open = false;
                                        this.save(window, cx);
                                    })),
                            )
                            .child(
                                menu_row("pdf-title-save-as", "Save As…".to_string())
                                    .no_drag()
                                    .opacity(0.5),
                            )
                            .child(
                                menu_row("pdf-title-print", "Print…".to_string())
                                    .no_drag()
                                    .opacity(0.5),
                            )
                            .child(
                                menu_row("pdf-title-share", "Share".to_string())
                                    .no_drag()
                                    .opacity(0.5),
                            ),
                        )
                    }),
            )
            .child(div().flex_1().min_w_0())
            .child(
                toolbar_icon_button("pdf-share", PDF_SHARE_SVG, dark, icon_color)
                    .tip("Share", None)
                    .no_drag()
                    .opacity(0.5),
            )
    }

    /// Work-mode button group, centred on the PDF viewport regardless of the
    /// sidebar state. Positioned absolutely by `render_chrome`.
    fn render_workmode_group(&self, dark: bool, muted: Hsla, cx: &mut Context<Self>) -> AnyElement {
        let icon_color: Hsla = if dark {
            rgb(0xE7E7E7).into()
        } else {
            rgb(0x1D1D1F).into()
        };
        let work_mode = self.reader.read(cx).work_mode();
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                toolbar_toggle_button(
                    "pdf-markup",
                    PDF_MARKUP_SVG,
                    dark,
                    icon_color,
                    work_mode == WorkMode::Markup,
                )
                .tip("Comment", None)
                .no_drag()
                .on_click(cx.listener(Self::set_markup_tool)),
            )
            .child(
                toolbar_toggle_button(
                    "pdf-edit",
                    PDF_EDIT_SVG,
                    dark,
                    icon_color,
                    work_mode == WorkMode::Edit,
                )
                .tip("Edit PDF content", None)
                .no_drag()
                .on_click(cx.listener(Self::set_edit_tool)),
            )
            .child(
                toolbar_toggle_button(
                    "pdf-fillsign",
                    PDF_FILLSIGN_SVG,
                    dark,
                    icon_color,
                    work_mode == WorkMode::FillSign,
                )
                .tip("Fill & Sign", None)
                .no_drag()
                .on_click(cx.listener(Self::set_fillsign_tool)),
            )
            .child(
                toolbar_toggle_button(
                    "pdf-pages",
                    PDF_PAGES_SVG,
                    dark,
                    icon_color,
                    self.pages_view_active,
                )
                .tip("Show All Pages", None)
                .no_drag()
                .on_click(cx.listener(Self::set_pages_view)),
            )
            .child(
                div()
                    .relative()
                    .child(
                        toolbar_toggle_button(
                            "pdf-tools",
                            PDF_TOOLS_SVG,
                            dark,
                            icon_color,
                            self.tools_popover_open,
                        )
                        .tip("tools", None)
                        .no_drag()
                        .on_click(cx.listener(Self::toggle_tools)),
                    )
                    .when(self.tools_popover_open, |d| {
                        d.child(deferred(
                            div()
                                .id("pdf-tools-dismiss")
                                .absolute()
                                .top(px(0.))
                                .left(px(0.))
                                .size(px(0.))
                                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                    this.close_tools_popover(cx);
                                })),
                        ))
                        .child(
                            deferred(self.render_tools_popover(dark, muted, cx)).with_priority(1),
                        )
                    }),
            )
            .into_any_element()
    }

    /// Full-width titlebar row. The thin line at the sidebar's right edge is
    /// the GPUI equivalent of `NSTrackingSeparatorToolbarItem` (divider 0).
    fn render_chrome(
        &self,
        dark: bool,
        sidebar_width: Pixels,
        center_width: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let center_x = sidebar_width + center_width / 2.;
        // quiet-md Theme::bg_body(): the content plane extends through the
        // top chrome so the PDF canvas and toolbar read as one surface. In
        // pages mode the grid's background reaches the window edge (Swift
        // adds PagesViewController.view over the whole content view), so the
        // chrome must use the same fill instead of the reader's white plane.
        let palette = crate::chrome::ChromePalette::new(dark);
        let content_bg = if self.pages_view_active {
            pages_background(dark)
        } else {
            palette.content_bg
        };
        let muted = palette.muted;
        div()
            .h(TOOLBAR_HEIGHT)
            .flex_none()
            .relative()
            .flex()
            .flex_row()
            // The whole titlebar row is draggable; its second click zooms the
            // window, like quiet-md. Controls opt out with `no_drag`.
            .title_bar()
            .child(
                div()
                    .absolute()
                    .top(px(0.))
                    .bottom(px(0.))
                    .bg(content_bg)
                    .when(self.pages_view_active, |fill| {
                        fill.left(px(0.)).right(px(0.))
                    })
                    .when(!self.pages_view_active, |fill| {
                        fill.left(sidebar_width).w(center_width)
                    }),
            )
            .when(self.sidebar_width > px(0.), |d| {
                d.child(self.render_sidebar_header(dark, cx))
            })
            .child(self.render_toolbar(dark, cx))
            // Work-mode buttons are centred on the PDF viewport, not the
            // toolbar: stable whether the sidebar is open or closed.
            .child(
                div()
                    .absolute()
                    .left(center_x - px(91.))
                    .top(px(11.))
                    .child(self.render_workmode_group(dark, muted, cx)),
            )
    }
}

impl Focusable for PdfWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl crate::chrome::ChromeHost for PdfWindow {
    fn chrome_split_width(&self, edge: crate::chrome::PaneEdge) -> Pixels {
        match edge {
            crate::chrome::PaneEdge::Left => self.sidebar_width,
            crate::chrome::PaneEdge::Right => self.inspector_width,
        }
    }

    fn chrome_split_other_width(&self, _edge: crate::chrome::PaneEdge) -> Pixels {
        // PDF clamps against the centre column only.
        px(0.)
    }

    fn chrome_split_spec(&self, edge: crate::chrome::PaneEdge) -> crate::chrome::SplitSpec {
        use crate::chrome::{PaneEdge, SplitSpec};
        let (min, max) = match edge {
            PaneEdge::Left => (PDF_SIDEBAR_MIN, PDF_SIDEBAR_MAX),
            PaneEdge::Right => (PDF_INSPECTOR_MIN, PDF_INSPECTOR_MAX),
        };
        SplitSpec {
            edge,
            min,
            max,
            center_min: PDF_CENTER_MIN,
        }
    }

    fn chrome_center_min(&self) -> Pixels {
        PDF_CENTER_MIN
    }

    fn chrome_dragging(&self) -> Option<crate::chrome::PaneEdge> {
        use crate::chrome::PaneEdge;
        match self.sidebar_drag {
            Some(PaneDrag::Sidebar) => Some(PaneEdge::Left),
            Some(PaneDrag::Inspector) => Some(PaneEdge::Right),
            None => None,
        }
    }

    fn chrome_begin_drag(&mut self, edge: crate::chrome::PaneEdge, cx: &mut Context<Self>) {
        use crate::chrome::PaneEdge;
        self.sidebar_drag = Some(match edge {
            PaneEdge::Left => PaneDrag::Sidebar,
            PaneEdge::Right => PaneDrag::Inspector,
        });
        cx.notify();
    }

    fn chrome_end_drag(&mut self, cx: &mut Context<Self>) {
        // Persist once, not on every pointer move.
        if let Some((edge, width)) = self.pending_split_width.take() {
            match edge {
                crate::chrome::PaneEdge::Left => {
                    crate::settings::set_pdf_sidebar(self.sidebar_open, width.into());
                }
                crate::chrome::PaneEdge::Right => {
                    crate::settings::set_pdf_inspector_width(width.into());
                }
            }
        }
        self.sidebar_drag = None;
        cx.notify();
    }

    fn chrome_set_width(
        &mut self,
        edge: crate::chrome::PaneEdge,
        width: Pixels,
        cx: &mut Context<Self>,
    ) {
        use crate::chrome::PaneEdge;
        match edge {
            PaneEdge::Left => {
                self.sidebar_width = width;
                self.sidebar_restored_width = width;
            }
            PaneEdge::Right => {
                self.inspector_width = width;
            }
        }
        self.pending_split_width = Some((edge, width));
        cx.notify();
    }
}

impl Render for PdfWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // macOS `PageView.deinit`: a page whose render resources were released
        // may still hold unsaved edits. The dirty check is async, so it is
        // kicked off from the page-release subscription and consumed here
        // where a `Window` is available to run `save`.
        if self.pending_page_release_save {
            self.pending_page_release_save = false;
            if self.save_status != SaveStatus::Saving {
                let actor = self.actor.clone();
                let weak = cx.entity().downgrade();
                let handle = window.window_handle();
                cx.spawn(async move |_, app| {
                    let Ok(Ok(dirty)) = actor.is_dirty().await else {
                        return;
                    };
                    if !dirty {
                        return;
                    }
                    let _ = app.update_window(handle, |_, window, app| {
                        if let Some(this) = weak.upgrade() {
                            this.update(app, |this, cx| {
                                if this.save_status != SaveStatus::Saving {
                                    this.save(window, cx);
                                }
                            });
                        }
                    });
                })
                .detach();
            }
        }
        // Advance both pane slides. `request_animation_frame` below keeps
        // requesting frames while either is in progress.
        let mut pane_animating = false;
        if let Some(anim) = self.sidebar_anim {
            let elapsed = anim.started.elapsed();
            if elapsed >= PANE_ANIM_DURATION {
                self.sidebar_width = anim.to;
                self.sidebar_anim = None;
            } else {
                let t = elapsed.as_secs_f32() / PANE_ANIM_DURATION.as_secs_f32();
                let eased = 1.0 - (1.0 - t).powi(3);
                let from: f32 = anim.from.into();
                let to: f32 = anim.to.into();
                self.sidebar_width = px(from + (to - from) * eased);
                pane_animating = true;
            }
        }
        if let Some(anim) = self.inspector_anim {
            let elapsed = anim.started.elapsed();
            if elapsed >= PANE_ANIM_DURATION {
                self.inspector_visible_width = anim.to;
                self.inspector_anim = None;
            } else {
                let t = elapsed.as_secs_f32() / PANE_ANIM_DURATION.as_secs_f32();
                let eased = 1.0 - (1.0 - t).powi(3);
                let from: f32 = anim.from.into();
                let to: f32 = anim.to.into();
                self.inspector_visible_width = px(from + (to - from) * eased);
                pane_animating = true;
            }
        }
        if self.inspector_open && self.inspector_anim.is_none() {
            // Follow divider drags even while the inspector is already open.
            self.inspector_visible_width = self.inspector_width;
        }
        if self.scrollbar.is_none() {
            let handle = self.reader.read(cx).scroll_handle().clone();
            self.scrollbar = Some(crate::scrollbar::ScrollBar::new(handle));
        }
        let sidebar_width = self.sidebar_width;
        let glass_dark = crate::chrome::is_dark(window.appearance());
        let inspector_width = self.inspector_visible_width;
        self.chrome.glass.sync(
            if self.sidebar_open {
                f32::from(sidebar_width)
            } else {
                0.
            },
            f32::from(inspector_width),
            window,
            glass_dark,
        );
        self.navigation
            .update(cx, |nav, _| nav.set_sidebar_width(sidebar_width));
        // Keep the AI panel's read-only document context fresh.
        let title = self
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let page_count = self.reader.read(cx).page_count();
        let current_page = self.reader.read(cx).current_page() + 1;
        let selection = self.selection_text.as_ref().map(|s| s.to_string());
        self.ai_panel.update(cx, |panel, _| {
            panel.set_host(std::sync::Arc::new(crate::ai_panel::AiHostSnapshot {
                title,
                page_count,
                current_page,
                selected_text: selection,
                supports_vision: true,
                page_texts: self.ai_page_texts.clone(),
            }));
        });
        let drag = self.sidebar_drag;
        let sidebar_visible = self.sidebar_width > px(0.);
        let left = if sidebar_visible {
            div()
                .h_full()
                .w(self.sidebar_width)
                .flex_shrink_0()
                .child(if self.sidebar_mode == SidebarMode::AiChat {
                    self.ai_panel.clone().into_any_element()
                } else {
                    self.navigation.clone().into_any_element()
                })
                .into_any_element()
        } else {
            div().w(px(0.)).h_full().into_any_element()
        };
        let right = self.pane(
            PaneDrag::Inspector,
            "Inspector",
            inspector_width,
            inspector_width > px(0.),
            matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
            cx,
        );
        let reader = self.reader.clone();
        let center_width = window.viewport_size().width - sidebar_width - inspector_width;
        self.pages_overlay_width = window.viewport_size().width;
        self.pages_viewport_height = window.viewport_size().height - TOOLBAR_HEIGHT;
        self.reader
            .update(cx, |reader, _| reader.set_layout_width(center_width.into()));
        self.markup_toolbar
            .update(cx, |toolbar, _| toolbar.set_available_width(center_width));
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let scrollbar_el = self.scrollbar.as_ref().map(|bar| bar.render(dark));

        // Mirrors macOS `PDFPageNumberView`: a translucent pill in the
        // bottom-right that fades in on scroll and hides itself after a hold.
        let page_indicator_alpha = self.page_indicator.opacity(window);
        let page_indicator = (page_indicator_alpha > 0. && !self.pages_view_active).then(|| {
            let palette = crate::chrome::ChromePalette::new(dark);
            let total = page_count.max(1);
            let current = (self.page_indicator_page + 1).min(total);
            div()
                .id("pdf-page-indicator")
                .absolute()
                // Anchor to the reader's right edge, not the window's: with
                // the inspector open, the window's right edge is the panel.
                .right(PAGE_INDICATOR_INSET_X + inspector_width)
                .bottom(PAGE_INDICATOR_INSET_Y)
                .w(PAGE_INDICATOR_WIDTH)
                .rounded(PAGE_INDICATOR_RADIUS)
                .bg(if dark { rgb(0x2C2C2E) } else { rgb(0xF6F6F6) })
                .shadow(vec![BoxShadow {
                    color: hsla(0., 0., 0., 0.2),
                    offset: point(px(0.), px(-2.)),
                    blur_radius: px(8.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .opacity(page_indicator_alpha)
                .child(
                    div()
                        .h(PAGE_INDICATOR_HEIGHT)
                        .w_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.))
                        .text_color(palette.muted)
                        .child(format!("{current} / {total}")),
                )
                .into_any_element()
        });

        // Mirrors macOS `BookmarkCornerView`: hover-revealed, always visible
        // while the Bookmark sidebar tab is selected. Anchor to the current
        // page's visible bounds, not the window corner.
        let bookmark_always = self.sidebar_open
            && self.sidebar_mode == SidebarMode::Navigation
            && self.bookmark_tab_selected;
        let bookmark_page_bounds = self.reader.read(cx).current_page_bounds_in_view();
        let bookmark_visible = bookmark_always || self.bookmark_hover;
        let bookmark_alpha = self.bookmark_corner.opacity(bookmark_visible, window);
        let bookmark_corner =
            (bookmark_alpha > 0. && !self.pages_view_active && bookmark_page_bounds.is_some())
                .then(|| {
                    let bounds = bookmark_page_bounds.expect("checked above");
                    let max_left = f32::from(center_width)
                        - f32::from(BOOKMARK_CORNER_SIZE)
                        - f32::from(BOOKMARK_CORNER_INSET);
                    let left = ((f32::from(bounds.right())
                        - f32::from(BOOKMARK_CORNER_SIZE)
                        - f32::from(BOOKMARK_CORNER_INSET))
                    .max(0.))
                    .min(max_left.max(0.));
                    let marked = self.page_bookmarked;
                    div()
                        .id("pdf-bookmark-corner")
                        .absolute()
                        .top(bounds.top())
                        .left(px(left))
                        .w(BOOKMARK_CORNER_SIZE)
                        .h(BOOKMARK_CORNER_SIZE)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .opacity(bookmark_alpha)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(Self::toggle_bookmark))
                        .tip(
                            if marked {
                                "Remove Bookmark"
                            } else {
                                "Add Bookmark"
                            },
                            None,
                        )
                        .child(
                            svg()
                                .data(if marked {
                                    BOOKMARK_FILL_SVG
                                } else {
                                    BOOKMARK_SVG
                                })
                                .size(px(18.))
                                .text_color(if marked { rgb(0xFF3B30) } else { rgb(0x007AFF) }),
                        )
                        .into_any_element()
                });

        // Register the text-input (IME) handler while a text session is active.
        // Painted first (behind the reader) so it never intercepts clicks; its
        // bounds are the coordinate space the platform uses for candidates.
        // IME handler is needed both for PDF text editing and for the pending
        // Fill & Sign content block (Swift's inline NSTextInputClient view).
        let input_layer =
            (self.text_session.is_some() || self.fillsign_draft.is_some()).then(|| {
                // Clicking the page focuses `PdfView`, so register the handler under
                // whichever focus is currently active while still routing text to
                // this window entity.
                let reader_focus = self.reader.read(cx).focus_handle(cx);
                let focus = if reader_focus.is_focused(window) {
                    reader_focus
                } else {
                    self.focus.clone()
                };
                let entity = cx.entity();
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, entity.clone()),
                            cx,
                        );
                    },
                )
                .absolute()
                .inset(px(0.))
                .into_any_element()
            });

        // macOS `drawMarkedText`: the IME composing string is drawn at the
        // caret as a capsule without touching the page content. Committed text
        // only reaches the PDF through `replace_text_in_range`.
        let marked_capsule = self.marked_text.as_ref().and_then(|marked| {
            let caret = self.reader.read(cx).text_caret_window_rect()?;
            let font_px = (caret.size.height * 0.9).clamp(10.0, 96.0);
            Some(
                div()
                    .absolute()
                    .left(px(caret.origin.x))
                    .top(px(caret.origin.y))
                    .px(px(3.))
                    .py(px(1.))
                    .rounded(px(2.))
                    .bg(rgba(0x3b82f62e))
                    .border_1()
                    .border_color(rgba(0x3b82f6ff))
                    .text_size(px(font_px))
                    .text_color(rgba(0x0b1220ff))
                    .child(marked.clone())
                    .into_any_element(),
            )
        });

        // LibraryWindow keeps this layer transparent when the native glass
        // view is available; an opaque fill here would cover the glass that
        // sits beneath GPUI's surface.
        let workspace_bg = crate::chrome::ChromePalette::new(dark).workspace_bg;
        div()
            .id("pdf-workspace")
            .key_context("pdf")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .bg(workspace_bg)
            .on_key_down(cx.listener(Self::on_save_key))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let page_bounds = this.reader.read(cx).current_page_bounds_in_view();
                let hover = page_bounds.is_some_and(|bounds| {
                    let hot = f32::from(BOOKMARK_HOT_ZONE);
                    let right = f32::from(sidebar_width) + f32::from(bounds.right());
                    let top = f32::from(TOOLBAR_HEIGHT) + f32::from(bounds.top());
                    let x = f32::from(event.position.x);
                    let y = f32::from(event.position.y);
                    (right - hot..=right).contains(&x) && (top..=top + hot).contains(&y)
                });
                if hover != this.bookmark_hover {
                    this.bookmark_hover = hover;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &Save, window, cx| this.save(window, cx)))
            .capture_action(cx.listener(|this, _: &Undo, _, cx| {
                this.undo(cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &Redo, _, cx| {
                this.redo(cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &crate::menu::PreviousPage, _, cx| {
                this.previous_page(cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &crate::menu::NextPage, _, cx| {
                this.next_page(cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &crate::menu::FirstPage, _, cx| {
                this.first_page(cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &crate::menu::LastPage, _, cx| {
                this.last_page(cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &crate::menu::GoBack, _, cx| {
                this.go_back(cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &crate::menu::GoForward, _, cx| {
                this.go_forward(cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &ReadTool, window, cx| {
                this.set_read_tool(&ClickEvent::default(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &EditMode, window, cx| {
                this.set_edit_tool(&ClickEvent::default(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &TextTool, _window, cx| {
                this.begin_text_edit(cx);
            }))
            .on_action(cx.listener(|this, _: &PagesView, window, cx| {
                this.set_pages_view(&ClickEvent::default(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &CancelTool, window, cx| {
                this.cancel_tool(window, cx);
            }))
            .on_action(cx.listener(|this, _: &MarkupHighlight, _, cx| {
                this.apply_markup_from_menu(MarkupSubtype::Highlight, cx);
            }))
            .on_action(cx.listener(|this, _: &MarkupUnderline, _, cx| {
                this.apply_markup_from_menu(MarkupSubtype::Underline, cx);
            }))
            .on_action(cx.listener(|this, _: &MarkupStrikeout, _, cx| {
                this.apply_markup_from_menu(MarkupSubtype::Strikeout, cx);
            }))
            .on_action(cx.listener(|this, _: &MarkupNote, _, cx| {
                this.on_markup_tool_selected(MarkupTool::StickyNote, cx);
            }))
            // Mouse side buttons 3/4 (macOS AppDelegate.swift): back/forward.
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, _, cx| {
                    this.go_back(cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, _, cx| {
                    this.go_forward(cx);
                    cx.stop_propagation();
                }),
            )
            .flex()
            .flex_col()
            .child(self.render_chrome(dark, sidebar_width, center_width, cx))
            .child(
                div()
                    .id("pdf-workspace")
                    .relative()
                    // Give percentage-height children a definite height. A
                    // flex-grown workspace can otherwise leave the inspector's
                    // h_full subtree with no usable layout height.
                    .h(window.viewport_size().height - TOOLBAR_HEIGHT)
                    .w_full()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .child(left)
                    .child(
                        div()
                            .id("pdf-center-column")
                            // The PDF view has a large intrinsic content width.
                            // Constrain this column explicitly so it cannot
                            // push the inspector beyond the window viewport.
                            .w(center_width)
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .bg(if dark { rgb(0x1C1C1C) } else { rgb(0xFFFFFF) })
                            .children(self.tab_bar.take())
                            .child(
                                div()
                                    .id("pdf-center")
                                    .relative()
                                    .flex_1()
                                    .h_full()
                                    .min_w(PDF_CENTER_MIN)
                                    .bg(if dark { rgb(0x1C1C1C) } else { rgb(0xFFFFFF) })
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                            this.open_context_menu(ev.position, cx);
                                        }),
                                    )
                                    .when_some(input_layer, |d, layer| d.child(layer))
                                    .child(reader)
                                    // MarkupToolbar is an overlay on the PDF area,
                                    // matching UnifiedOverlayController: it must not
                                    // take part in flex layout or shrink the reader.
                                    .when(
                                        self.reader.read(cx).work_mode() == WorkMode::Markup,
                                        |d| d.child(self.markup_toolbar.clone()),
                                    )
                                    .when(self.reader.read(cx).work_mode() == WorkMode::Edit, |d| {
                                        d.child(self.edit_toolbar.clone())
                                    })
                                    .when(
                                        self.reader.read(cx).work_mode() == WorkMode::FillSign,
                                        |d| d.child(self.fillsign_toolbar.clone()),
                                    )
                                    .children(self.render_signature_popover(window, dark, cx))
                                    // Text editing is now driven by the right-side
                                    // TextFormatPanel; the old floating debug overlay
                                    // (text_edit_panel) is intentionally not mounted.
                                    .children(self.fillsign_draft_panel())
                                    .children(self.form_field_panel())
                                    .child(self.markup_panel.clone())
                                    .when(self.annotation_panel.is_some(), |d| {
                                        d.child(deferred(
                                            div()
                                                .id("pdf-annotation-dismiss")
                                                .absolute()
                                                .top(px(0.))
                                                .left(px(0.))
                                                .size(px(0.))
                                                .on_mouse_down_out(cx.listener(
                                                    |this, _, _, cx| {
                                                        this.close_annotation_panel(cx)
                                                    },
                                                )),
                                        ))
                                    })
                                    .children(self.render_annotation_panel(window, dark, cx))
                                    .when_some(bookmark_corner, |d, corner| d.child(corner)),
                            ),
                    )
                    .child(right)
                    .children(self.pages_panel(dark, cx))
                    .children(self.watermark_panel(window, dark, cx))
                    .children(self.pages_transition_overlay())
                    .children(
                        self.sidebar_drag
                            .map(|_| crate::chrome::resize_overlay::<Self>(cx)),
                    )
                    .children(scrollbar_el),
            )
            .child(if self.sidebar_open && drag != Some(PaneDrag::Inspector) {
                crate::chrome::resize_strip::<Self>(
                    "pdf-sidebar-resize",
                    crate::chrome::PaneEdge::Left,
                    self.sidebar_width,
                    drag == Some(PaneDrag::Sidebar),
                    crate::chrome::ChromePalette::new(dark).accent,
                    cx,
                )
            } else {
                div().into_any_element()
            })
            .child(if self.inspector_open && drag != Some(PaneDrag::Sidebar) {
                crate::chrome::resize_strip::<Self>(
                    "pdf-inspector-resize",
                    crate::chrome::PaneEdge::Right,
                    self.inspector_width,
                    drag == Some(PaneDrag::Inspector),
                    crate::chrome::ChromePalette::new(dark).accent,
                    cx,
                )
            } else {
                div().into_any_element()
            })
            .when_some(marked_capsule, |d, layer| d.child(layer))
            .when(self.context_menu.is_some(), |d| {
                d.child(deferred(
                    div()
                        .id("pdf-context-dismiss")
                        .absolute()
                        .top(px(0.))
                        .left(px(0.))
                        .size(px(0.))
                        .on_mouse_down_out(
                            cx.listener(|this, _, _, cx| this.close_context_menu(cx)),
                        ),
                ))
            })
            .when_some(self.context_menu.clone(), |d, (position, state)| {
                d.child(crate::context_menu::render_context_menu(
                    &state,
                    position,
                    dark,
                    cx,
                    |this, id, window, cx| this.handle_context_menu_action(id, window, cx),
                ))
            })
            .when(pane_animating, |d| {
                d.child(
                    canvas(
                        |_, _, _| {},
                        |_, _, window, _| window.request_animation_frame(),
                    )
                    .absolute()
                    .size_0(),
                )
            })
            // Kept on the viewport-sized workspace rather than #pdf-center
            // (PdfView pins its height one toolbar below the visible area);
            // its right offset accounts for the inspector width so the pill
            // stays over the reader instead of the inspector panel.
            .when_some(page_indicator, |d, indicator| d.child(indicator))
    }
}

/// Paint the Pages grid selection ring around the PDF page's actual drawn
/// rect, mirroring macOS `PageThumbnailItem.updateSelectionOverlayFrame`.
fn paint_pages_selection(
    bounds: Bounds<Pixels>,
    image: Option<&Arc<RenderImage>>,
    color: Hsla,
    window: &mut Window,
) {
    let content = image
        .and_then(|image| {
            let image_size = image.size(0);
            let image_w = image_size.width.0 as f32;
            let image_h = image_size.height.0 as f32;
            (image_w > 0.0 && image_h > 0.0).then(|| {
                let scale = (bounds.size.width.as_f32() / image_w)
                    .min(bounds.size.height.as_f32() / image_h);
                let w = image_w * scale;
                let h = image_h * scale;
                Bounds::new(
                    point(
                        bounds.origin.x + px((bounds.size.width.as_f32() - w) * 0.5),
                        bounds.origin.y + px((bounds.size.height.as_f32() - h) * 0.5),
                    ),
                    size(px(w), px(h)),
                )
            })
        })
        .unwrap_or(bounds);

    // Expand around the actual page content, then clip to the thumbnail
    // container exactly like the macOS overlay.
    let expand = px(4.);
    let x0 = (content.origin.x - expand).max(bounds.origin.x);
    let y0 = (content.origin.y - expand).max(bounds.origin.y);
    let x1 =
        (content.origin.x + content.size.width + expand).min(bounds.origin.x + bounds.size.width);
    let y1 =
        (content.origin.y + content.size.height + expand).min(bounds.origin.y + bounds.size.height);

    let border = px(3.);
    let half = px(border.as_f32() * 0.5);
    let x0 = x0 + half;
    let y0 = y0 + half;
    let x1 = x1 - half;
    let y1 = y1 - half;
    let radius = px(4.0f32
        .min((x1 - x0).as_f32() * 0.5)
        .min((y1 - y0).as_f32() * 0.5));

    let mut builder = PathBuilder::stroke(border);
    builder.move_to(point(x0 + radius, y0));
    builder.line_to(point(x1 - radius, y0));
    builder.arc_to(
        point(radius, radius),
        px(0.),
        false,
        true,
        point(x1, y0 + radius),
    );
    builder.line_to(point(x1, y1 - radius));
    builder.arc_to(
        point(radius, radius),
        px(0.),
        false,
        true,
        point(x1 - radius, y1),
    );
    builder.line_to(point(x0 + radius, y1));
    builder.arc_to(
        point(radius, radius),
        px(0.),
        false,
        true,
        point(x0, y1 - radius),
    );
    builder.line_to(point(x0, y0 + radius));
    builder.arc_to(
        point(radius, radius),
        px(0.),
        false,
        true,
        point(x0 + radius, y0),
    );
    builder.close();
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

fn tool_for_kind(kind: ToolKind) -> Option<arc_pdf_model::FillSignTool> {
    match kind {
        ToolKind::FillText => Some(arc_pdf_model::FillSignTool::Text),
        ToolKind::FillSignature => Some(arc_pdf_model::FillSignTool::Signature),
        ToolKind::FillDate => Some(arc_pdf_model::FillSignTool::Date),
        ToolKind::FillCheck => Some(arc_pdf_model::FillSignTool::Check),
        ToolKind::FillCross => Some(arc_pdf_model::FillSignTool::Cross),
        ToolKind::FillStamp => Some(arc_pdf_model::FillSignTool::Stamp),
        ToolKind::FillImage => Some(arc_pdf_model::FillSignTool::Image),

        _ => None,
    }
}

fn ink_bounds(points: &[Vec2]) -> (Rect, Vec<Vec2>) {
    let margin = 4.0f32;
    let min_x = points.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
    let min_y = points.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
    let max_x = points.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max);
    let max_y = points.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max);
    (
        Rect::new(
            min_x - margin,
            min_y - margin,
            (max_x - min_x) + margin * 2.0,
            (max_y - min_y) + margin * 2.0,
        ),
        points.to_vec(),
    )
}

/// Civil date from Unix days (Howard Hinnant's algorithm). Avoids pulling a
/// date crate into the UI layer just for the Fill & Sign date tool.
fn today_string() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let days = secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = year + if month <= 2 { 1 } else { 0 };
    format!("{year:04}-{:02}-{:02}", month, day)
}

fn text_utf16_len(character: &arc_pdf_model::CharacterInfo) -> usize {
    if character.is_hard_line_break {
        1
    } else if character.is_soft_line_break {
        0
    } else {
        character.semantic_text.encode_utf16().count()
    }
}

/// Concatenate the editable text as the IME sees it (hard breaks as `\n`).
fn document_text(model: &arc_pdf_model::TextModel) -> String {
    let mut out = String::new();
    for character in &model.characters {
        if character.is_hard_line_break {
            out.push('\n');
        } else if character.is_soft_line_break {
            continue;
        } else {
            out.push_str(&character.semantic_text);
        }
    }
    out
}

fn utf16_offset_for_char(model: &arc_pdf_model::TextModel, char_index: usize) -> usize {
    model
        .characters
        .iter()
        .take(char_index)
        .map(text_utf16_len)
        .sum()
}

fn char_index_for_utf16(model: &arc_pdf_model::TextModel, offset: usize) -> usize {
    let mut accum = 0usize;
    for (index, character) in model.characters.iter().enumerate() {
        if offset <= accum {
            return index;
        }
        accum += text_utf16_len(character);
        if offset <= accum {
            return index + 1;
        }
    }
    model.characters.len()
}

impl EntityInputHandler for PdfWindow {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        if self.text_session.is_none() && self.fillsign_draft.is_some() {
            let text = self.fillsign_draft.as_ref()?.text.clone();
            let units: Vec<u16> = text.encode_utf16().collect();
            let start = range.start.min(units.len());
            let end = range.end.min(units.len()).max(start);
            *adjusted_range = Some(start..end);
            return Some(String::from_utf16_lossy(&units[start..end]));
        }
        let model = self.text_session.as_ref()?.current();
        let text = document_text(model);
        let units: Vec<u16> = text.encode_utf16().collect();
        let start = range.start.min(units.len());
        let end = range.end.min(units.len()).max(start);
        *adjusted_range = Some(start..end);
        Some(String::from_utf16_lossy(&units[start..end]))
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        if self.text_session.is_none() && self.fillsign_draft.is_some() {
            let caret = self.fillsign_draft.as_ref()?.text.encode_utf16().count();
            return Some(UTF16Selection {
                range: caret..caret,
                reversed: false,
            });
        }
        let model = self.text_session.as_ref()?.current();
        let caret = utf16_offset_for_char(model, self.text_caret);
        Some(UTF16Selection {
            range: caret..caret,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let marked = self.marked_text.as_ref()?;
        let start = if self.text_session.is_none() && self.fillsign_draft.is_some() {
            self.fillsign_draft.as_ref()?.text.encode_utf16().count()
        } else {
            let model = self.text_session.as_ref()?.current();
            utf16_offset_for_char(model, self.text_caret)
        };
        Some(start..start + marked.encode_utf16().count())
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.marked_text.take().is_some() {
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.text_session.is_none() && self.fillsign_draft.is_some() {
            // IME commit (or plain insertion) appends at the draft caret;
            // composing text was never added to the draft itself.
            self.marked_text.take();
            if let Some(draft) = self.fillsign_draft.as_mut() {
                draft.text.push_str(text);
            }
            cx.notify();
            return;
        }
        let Some(model) = self
            .text_session
            .as_ref()
            .map(|session| session.current().clone())
        else {
            return;
        };
        // Composing text was never inserted into the model, so its commit lands
        // at the caret; otherwise honour the platform-provided range.
        let composing = self.marked_text.take().is_some();
        let (start, end) = if composing {
            (self.text_caret, self.text_caret)
        } else if let Some(range) = range {
            (
                char_index_for_utf16(&model, range.start),
                char_index_for_utf16(&model, range.end),
            )
        } else {
            (self.text_caret, self.text_caret)
        };
        let before = model.clone();
        let start = start.min(model.characters.len());
        let end = end.min(model.characters.len()).max(start);
        if start < end {
            if let Some(session) = self.text_session.as_mut() {
                let mut next = session.current().clone();
                if next.delete_range(start..end) {
                    session.set_current(next);
                }
            }
        }
        // Delete + insert from one IME commit form a single undo entry.
        self.commit_insert(start, text, cx);
        self.push_text_preview(before, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Mirrors macOS `setMarkedText`: store the composing string and draw it
        // as a caret-anchored capsule; the paragraph is untouched until the IME
        // commits through `replace_text_in_range`.
        self.marked_text = if new_text.is_empty() {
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
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // macOS anchors the candidate window with `firstRect(forCharacterRange:)`;
        // mirror that using the caret's window-space rect (same mapping as the
        // painted caret) so candidates sit on the glyph being edited.
        let caret = self.reader.read(cx).text_caret_window_rect();
        let rect = caret.unwrap_or_else(|| {
            Rect::new(
                element_bounds.origin.x.as_f32(),
                element_bounds.origin.y.as_f32(),
                1.0,
                18.0,
            )
        });
        Some(Bounds::new(
            point(px(rect.origin.x), px(rect.origin.y)),
            gpui::size(px(rect.size.width.max(1.0)), px(rect.size.height.max(1.0))),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }

    fn accepts_text_input(&self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        self.text_session.is_some() || self.fillsign_draft.is_some()
    }
}
