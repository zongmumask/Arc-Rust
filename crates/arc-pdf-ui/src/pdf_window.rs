//! GPUI window for viewing a PDF document.
//!
//! First migration slice: the three-pane workspace shell. Sidebar and
//! inspector are structural placeholders; the center pane hosts the reader.

mod history;
mod tools;

use arc_pdf_core::{
    AnnotationEdit, AnnotationKind, AnnotationState, GlyphInfo, MarkupStyle, MarkupSubtype,
    PageSelection, Rect, SemanticTextSource, Vec2,
};

use crate::style::{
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

/// Desktop 1–15 SVGs, renamed to semantic names but kept in the exact visual
/// order of macOS `TextFormatPanelController` (align×4, B/I/Sup/Sub,
/// line/paragraph/character spacing, then the four z-order buttons).
const TF_ICON_SVGS: [&[u8]; 15] = [
    include_bytes!("../../../assets/svg/tf_align_left.svg"),      // 1
    include_bytes!("../../../assets/svg/tf_align_center.svg"),    // 2
    include_bytes!("../../../assets/svg/tf_align_right.svg"),     // 3
    include_bytes!("../../../assets/svg/tf_align_justify.svg"),   // 4
    include_bytes!("../../../assets/svg/tf_bold.svg"),            // 5
    include_bytes!("../../../assets/svg/tf_italic.svg"),          // 6
    include_bytes!("../../../assets/svg/tf_superscript.svg"),     // 7
    include_bytes!("../../../assets/svg/tf_subscript.svg"),       // 8
    include_bytes!("../../../assets/svg/tf_line_spacing.svg"),    // 9
    include_bytes!("../../../assets/svg/tf_paragraph_after.svg"), // 10
    include_bytes!("../../../assets/svg/tf_character_spacing.svg"), // 11
    include_bytes!("../../../assets/svg/tf_bring_to_front.svg"),  // 12
    include_bytes!("../../../assets/svg/tf_bring_forward.svg"),   // 13
    include_bytes!("../../../assets/svg/tf_send_backward.svg"),   // 14
    include_bytes!("../../../assets/svg/tf_send_to_back.svg"),    // 15
];

/// macOS `Constants.hoverBackgroundColor`: lightGray at 20% alpha.
const TF_HOVER_BG: Hsla = hsla(0., 0., 0.667, 0.2);

const PAGES_ASPECT: f32 = 1.414;
const PAGES_FLIGHT_DURATION: Duration = Duration::from_millis(300);
const PAGES_CROSSFADE_DURATION: Duration = Duration::from_millis(80);
const PAGES_BACKGROUND_FADE_DURATION: Duration = Duration::from_millis(150);

use crate::edit_toolbar::{EditTool, EditToolSelected, EditToolbar};
use crate::fillsign_toolbar::{FillSignToolSelected, FillSignToolbar};
use crate::markup_toolbar::{
    MarkupColorChanged, MarkupOpacityChanged, MarkupShapeChanged, MarkupStampSelected,
    MarkupStrokeChanged, MarkupTool, MarkupToolSelected, MarkupToolbar,
};
use crate::text_markup_panel::{LookupRequested, MarkupRequested, TextMarkupPanel, TranslateRequested};
use crate::window_state;
use arc_pdf_view::{
    AnnotationEdited, AnnotationPanelRequested, AnnotationSelected, EditActionRequested, EditPhase,
    FillSignActionRequested, InkDragCommitted, NavigationPanelState, PageFlightSource,
    PageResourcesReleased, PdfView, SelectionChanged, SelectionCommitted, ToolKind, WorkMode,
};
use crate::i18n::tr;
use arc_pdf_runtime::PdfiumActor;
use gpui::prelude::*;
use gpui::*;
use std::collections::HashMap;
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

/// Live formatting state for the right-side text format inspector.
/// Mirrors the fields of macOS `TextFormatPanelController` that are not
/// already stored in `TextModel` (font name/size/spacing live there).
#[derive(Clone, Debug)]
struct TextFormatState {
    alignment: TextAlignment,
    bold: bool,
    italic: bool,
    superscript: bool,
    subscript: bool,
    line_spacing: f32,
    paragraph_after: f32,
    character_spacing: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextAlignment { Left, Center, Right, Justify }

/// Actions behind the 12 icon buttons of the text-format panel.
#[derive(Clone, Copy)]
enum TfAction {
    Align(TextAlignment),
    Bold,
    Italic,
    Superscript,
    Subscript,
    BringToFront,
    BringForward,
    SendBackward,
    SendToBack,
}

/// One click of a `StepperInputView`, mirroring the macOS min/max/increment.
#[derive(Clone, Copy)]
enum TfStep {
    FontSize(f32),
    LineSpacing(f32),
    ParagraphAfter(f32),
    CharacterSpacing(f32),
}

impl Default for TextFormatState {
    fn default() -> Self {
        Self {
            alignment: TextAlignment::Left,
            bold: false,
            italic: false,
            superscript: false,
            subscript: false,
            line_spacing: 1.0,
            paragraph_after: 0.0,
            character_spacing: 0.0,
        }
    }
}

/// State for the anchored panel opened by clicking an existing annotation.
/// Mirrors macOS `AnnotationSelectSession` plus the subtype-specific panels.
#[derive(Clone, Debug)]
struct AnnotationPanelState {
    snapshot: arc_pdf_engine::AnnotationSnapshot,
    bounds: Bounds<Pixels>,
    note_draft: String,
    note_editing: bool,
    /// Matches Swift `StickyNoteSession`: an empty note is removed when its
    /// panel closes without committed content.
    is_empty_note_session: bool,
}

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
    tool: arc_pdf_core::FillSignTool,
    page: arc_pdf_core::PageId,
    rect: Rect,
    text: String,
}

/// Focused AcroForm widget. `point` is page-view space and is passed through
/// the Swift `setTextFieldValue` bridge on every committed value.
#[derive(Clone, Debug)]
struct FormFieldFocus {
    page: arc_pdf_core::PageId,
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

struct PagesToolbarTooltip {
    label: SharedString,
}

impl Render for PagesToolbarTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(6.))
            .bg(rgb(0x2C2C2E))
            .text_size(px(12.))
            .text_color(rgb(0xFFFFFF))
            .child(self.label.clone())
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

pub struct PdfWindow {
    path: PathBuf,
    sidebar_open: bool,
    /// Native glass behind the sidebar, matching the Library window.
    sidebar_glass: crate::platform::NativeSidebarGlass,
    sidebar_anim: Option<PaneAnimation>,
    /// Width remembered so collapsing then expanding restores the same size.
    sidebar_restored_width: Pixels,
    /// Native glass behind the right inspector, same material as the sidebar.
    inspector_glass: crate::platform::NativeSidebarGlass,
    inspector_anim: Option<PaneAnimation>,
    /// Animated width; 0 while collapsed, `inspector_width` while expanded.
    inspector_visible_width: Pixels,
    inspector_open: bool,
    /// Mirrors ArcPDFKit `Document.isPagesViewActive`: page organizer owns the
    /// document surface while open. It is a panel, not a `WorkMode` case.
    pages_view_active: bool,
    pages_closing: bool,
    page_selection: PageSelection,
    pages_error: Option<String>,
    pages_scroll_handle: ScrollHandle,
    pages_transition: Option<PagesTransition>,
    pages_transition_token: u64,
    pages_overlay_width: Pixels,
    pages_viewport_height: Pixels,
    pages_more_open: bool,
    /// Mirrors `toolsPopover?.isShown`: transient launcher, not a work mode.
    tools_popover_open: bool,
    sidebar_width: Pixels,
    inspector_width: Pixels,
    sidebar_drag: Option<PaneDrag>,
    actor: PdfiumActor,
    pub(crate) reader: Entity<PdfView>,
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
    selected_annotation: Option<arc_pdf_view::AnnotationSelection>,
    annotation_panel: Option<AnnotationPanelState>,
    /// Active text-edit session, created from an async `TextModel` snapshot.
    text_session: Option<arc_pdf_view::TextEditSession>,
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
    image_objects: HashMap<(arc_pdf_core::PageId, usize), arc_pdf_engine::ImageEdit>,
    /// Currently selected image object and its in-flight drag snapshot.
    selected_image: Option<(arc_pdf_core::PageId, usize)>,
    image_drag: Option<(Vec2, arc_pdf_engine::ObjectMatrix)>,
    /// URL buffer for the active link annotation.
    link_url: String,
    /// Whether the Link URL draft panel is visible.
    link_panel_open: bool,
    /// Page and point captured when the Link URL panel was opened.
    pending_link: Option<(arc_pdf_core::PageId, Vec2)>,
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
    pub fn observe_window_bounds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.observe_window_bounds(window, |_, window, _| {
            window_state::remember_pdf(window);
        })
        .detach();

        // macOS `windowShouldClose` → DocumentSaveManager: flush pending work
        // before letting the window (and its actor) go away. The callback is
        // synchronous, so we defer the async dirty check + save and close the
        // window from the save completion instead.
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, app| {
            let Some(this) = weak.upgrade() else {
                return true;
            };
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
                let Some(this) = weak.upgrade() else { return; };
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

    fn open_annotation_panel(
        &mut self,
        snapshot: arc_pdf_engine::AnnotationSnapshot,
        bounds: Option<Bounds<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        let note_draft = snapshot.contents.clone();
        // Bounds may be missing for a page outside the current viewport; the
        // panel still opens using a small fallback anchor.
        let bounds = bounds.unwrap_or_else(|| {
            Bounds::new(
                point(px(24.), px(80.)),
                size(
                    px(snapshot.rect.size.width.max(24.)),
                    px(snapshot.rect.size.height.max(24.)),
                ),
            )
        });
        let is_note = snapshot.subtype == arc_pdf_engine::AnnotationSubtype::Text;
        let is_empty_note_session = is_note && snapshot.contents.trim().is_empty();
        self.annotation_panel = Some(AnnotationPanelState {
            snapshot,
            bounds,
            note_draft,
            // macOS NotePanelController.viewDidAppear makes textView the first
            // responder, so a newly opened note is immediately editable.
            note_editing: is_note,
            is_empty_note_session,
        });
        cx.notify();
    }

    fn close_annotation_panel(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.annotation_panel.take() else {
            return;
        };

        // Swift `NotePanelController.viewDidDisappear` saves non-empty content;
        // Swift `StickyNoteSession.cleanup` deletes an annotation whose panel
        // was left empty.
        if panel.snapshot.subtype == arc_pdf_engine::AnnotationSubtype::Text {
            if panel.note_draft.trim().is_empty() && panel.is_empty_note_session {
                let page = panel.snapshot.page;
                let index = panel.snapshot.index;
                let actor = self.actor.clone();
                let weak = cx.entity().downgrade();
                cx.spawn(async move |_, cx| {
                    let _ = actor.remove_annotation(page, index).await;
                    if let Some(this) = weak.upgrade() {
                        cx.update_entity(&this, |window: &mut Self, cx| {
                            window
                                .reader
                                .update(cx, |reader, cx| reader.reload_annotations(cx));
                            window.refresh_history_status(cx);
                            cx.notify();
                        });
                    }
                })
                .detach();
            } else if !panel.note_draft.is_empty() && panel.note_draft != panel.snapshot.contents {
                let mut state = Self::annotation_state_from_snapshot(&panel.snapshot);
                state.contents = panel.note_draft.clone();
                self.commit_annotation_state(state, cx);
            }
        }

        self.selected_annotation = None;
        cx.notify();
    }

    fn annotation_state_from_snapshot(
        snapshot: &arc_pdf_engine::AnnotationSnapshot,
    ) -> AnnotationState {
        AnnotationState {
            page: snapshot.page,
            index: snapshot.index,
            subtype_raw: snapshot.subtype.as_raw(),
            rect: snapshot.rect,
            color: snapshot.color,
            alpha: snapshot.alpha,
            fill_color: snapshot.fill_color,
            fill_alpha: snapshot.fill_alpha,
            border_width: snapshot.border_width,
            contents: snapshot.contents.clone(),
            title: snapshot.title.clone(),
            name: snapshot.name.clone(),
            date_format: snapshot.date_format.clone(),
            quads: snapshot.quads.clone(),
            shape_type: snapshot.shape_type.clone(),
        }
    }

    fn sync_panel_snapshot(&mut self, state: &AnnotationState) {
        if let Some(panel) = self.annotation_panel.as_mut() {
            panel.snapshot.subtype = arc_pdf_engine::AnnotationSubtype::from_raw(state.subtype_raw);
            panel.snapshot.rect = state.rect;
            panel.snapshot.color = state.color;
            panel.snapshot.alpha = state.alpha;
            panel.snapshot.fill_color = state.fill_color;
            panel.snapshot.fill_alpha = state.fill_alpha;
            panel.snapshot.border_width = state.border_width;
            panel.snapshot.contents = state.contents.clone();
            panel.snapshot.title = state.title.clone();
            panel.snapshot.name = state.name.clone();
            panel.snapshot.date_format = state.date_format.clone();
            panel.snapshot.quads = state.quads.clone();
            panel.snapshot.shape_type = state.shape_type.clone();
        }
    }

    fn commit_annotation_state(&mut self, state: AnnotationState, cx: &mut Context<Self>) {
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let _ = actor
                .update_annotation(state.page, state.index, state.clone())
                .await;
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    window.reader.update(cx, |reader, cx| reader.reload_annotations(cx));
                    window.refresh_history_status(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn patch_annotation(
        &mut self,
        patch: impl FnOnce(&mut AnnotationState),
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.annotation_panel.as_ref() else {
            return;
        };
        let mut state = Self::annotation_state_from_snapshot(&panel.snapshot);
        patch(&mut state);
        self.sync_panel_snapshot(&state);
        self.commit_annotation_state(state, cx);
    }

    fn apply_annotation_color(&mut self, color: (f32, f32, f32), cx: &mut Context<Self>) {
        self.patch_annotation(
            |state| {
                state.color = color;
                state.alpha = 1.0;
            },
            cx,
        );
    }

    fn apply_annotation_fill(&mut self, color: Option<(f32, f32, f32)>, cx: &mut Context<Self>) {
        self.patch_annotation(
            |state| {
                state.fill_color = color;
                state.fill_alpha = if color.is_some() { 1.0 } else { 0.0 };
            },
            cx,
        );
    }

    fn apply_markup_subtype(&mut self, subtype: MarkupSubtype, cx: &mut Context<Self>) {
        self.patch_annotation(|state| state.subtype_raw = subtype.as_raw(), cx);
    }

    fn adjust_annotation_border_width(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.patch_annotation(
            |state| state.border_width = (state.border_width + delta).clamp(0.5, 30.0),
            cx,
        );
    }

    fn commit_annotation_note(&mut self, cx: &mut Context<Self>) {
        let Some(contents) = self
            .annotation_panel
            .as_ref()
            .map(|panel| panel.note_draft.clone())
        else {
            return;
        };
        self.patch_annotation(
            |state| {
                state.contents = contents;
            },
            cx,
        );
        if let Some(panel) = self.annotation_panel.as_mut() {
            panel.note_editing = false;
            panel.is_empty_note_session = false;
        }
        cx.notify();
    }

    fn delete_selected_annotation(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.annotation_panel.as_ref() else {
            return;
        };
        let page = panel.snapshot.page;
        let index = panel.snapshot.index;
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        self.annotation_panel = None;
        self.selected_annotation = None;
        cx.spawn(async move |_, cx| {
            let _ = actor.remove_annotation(page, index).await;
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    window.reader.update(cx, |reader, cx| reader.reload_annotations(cx));
                    window.refresh_history_status(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let (sidebar_open, sidebar_width_pt) = crate::settings::pdf_sidebar();
        let actor = PdfiumActor::spawn(cx, cx.background_executor());
        let navigation = cx.new(|cx| NavigationPanelState::new(actor.clone(), cx));
        let ai_panel = cx.new(|cx| crate::ai_panel::AiPanel::new(cx));
        let reader = cx.new(|cx| PdfView::new(actor.clone(), cx));
        cx.subscribe(&reader, |this, _, event: &AnnotationSelected, cx| {
            this.selected_annotation = Some(event.0);
            cx.notify();
        })
        .detach();
        cx.subscribe(&reader, |this, _, event: &AnnotationPanelRequested, cx| {
            match event.annotation.clone() {
                Some(snapshot) => this.open_annotation_panel(snapshot, event.bounds, cx),
                None => this.close_annotation_panel(cx),
            }
        })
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
            log::info!("[InkDrag] window got InkDragCommitted page={:?} index={} dx={:.2} dy={:.2}", event.page, event.index, event.dx, event.dy);
            let actor = this.actor.clone();
            let weak = cx.entity().downgrade();
            let reader = this.reader.downgrade();
            let page = event.page;
            let index = event.index;
            let dx = event.dx;
            let dy = event.dy;
            cx.spawn(async move |_, cx| {
                let moved = actor.move_ink_annotation(page, index, dx, dy).await;
                log::info!("[InkDrag] window actor.move result={:?}", moved.as_ref().map(|r| r.as_ref().map(|b| *b)));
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
                this.image_drag = None;
                return;
            }
            if event.phase == EditPhase::Move {
                this.move_image(event, cx);
                return;
            }
            match event.tool {
                ToolKind::Text => {
                    let page = arc_pdf_core::PageId(event.page as u32);
                    let point = Vec2::new(event.x, event.y);
                    let actor = this.actor.clone();
                    let weak = cx.entity().downgrade();
                    cx.spawn(async move |_, cx| {
                        let Ok(Ok(Some(paragraph))) = actor.paragraph_at(page, point).await else {
                            return;
                        };
                        // Mirror Swift `ParagraphDataModel.getCursorIndex(at:)`:
                        // resolve the caret from the paragraph's own glyph boxes
                        // (left/right half of the hit box), then lift it to the
                        // page-wide index space used by `text_session`.
                        let local = arc_pdf_engine::paragraph_caret_at(&paragraph, point);
                        let caret = (paragraph.start + local).min(paragraph.end);
                        if let Some(this) = weak.upgrade() {
                            cx.update_entity(&this, |window: &mut Self, cx| {
                                window.text_caret = caret;
                                window.reader.update(cx, |reader, cx| {
                                    reader.begin_text_edit_frame(&paragraph, caret, cx);
                                });
                                window.begin_text_edit(cx);
                            });
                        }
                    })
                    .detach();
                }
                ToolKind::Image => {
                    if let Some(key) = this.image_at(event) {
                        this.selected_image = Some(key);
                        if let Some(edit) = this.image_objects.get(&key) {
                            this.image_drag = Some((Vec2::new(event.x, event.y), edit.matrix));
                        }
                        cx.notify();
                    } else {
                        this.begin_image_edit(event, cx);
                    }
                }
                ToolKind::Link => this.begin_link_edit(event, cx),
                _ => {}
            }
        })
        .detach();
        let markup_panel = cx.new(|_| TextMarkupPanel::new());
        let markup_toolbar = cx.new(|_| MarkupToolbar::new());
        let edit_toolbar = cx.new(|_| EditToolbar::new());
        let fillsign_toolbar = cx.new(|_| FillSignToolbar::new());
        cx.subscribe(&fillsign_toolbar, |this, _, event: &FillSignToolSelected, cx| {
            this.switch_tool(WorkMode::FillSign, event.0.view_tool(), cx);
        })
        .detach();
        cx.subscribe(&reader, |this, _, event: &FillSignActionRequested, cx| {
            this.on_fillsign_action(event, cx);
        })
        .detach();
        cx.subscribe(&edit_toolbar, |this, _, event: &EditToolSelected, cx| {
            let kind = match event.0 {
                EditTool::Text => ToolKind::Text,
                EditTool::Image => ToolKind::Image,
                EditTool::Link => ToolKind::Link,
            };
            this.switch_tool(WorkMode::Edit, kind, cx);
        })
        .detach();
        cx.subscribe(&reader, |this, _, event: &SelectionChanged, cx| {
            // `SelectionChanged` also fires during a drag: keep the anchor up
            // to date but do not reveal the panel until mouse up commits it.
            if event.selection.is_none() {
                this.markup_panel
                    .update(cx, |panel, cx| panel.dismiss(cx));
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
                this.reader.update(cx, |reader, cx| reader.clear_selection(cx));
                return;
            }
            this.markup_panel.update(cx, |panel, cx| panel.commit(cx));
        })
        .detach();
        cx.subscribe(&markup_toolbar, |this, _, event: &MarkupToolSelected, cx| {
            this.on_markup_tool_selected(event.0, cx);
        })
        .detach();
        cx.subscribe(&markup_toolbar, |this, _, event: &MarkupOpacityChanged, cx| {
            this.markup_opacity = event.0;
            cx.notify();
        })
        .detach();
        cx.subscribe(&markup_toolbar, |this, _, event: &MarkupColorChanged, cx| {
            if let Some(style) = this.markup_style.as_mut() {
                style.color = event.0;
            }
            let cursor = this.markup_style.map(|style| style.subtype);
            this.reader.update(cx, |reader, cx| {
                reader.set_markup_cursor(cursor, event.0, cx)
            });
            cx.notify();
        })
        .detach();
        cx.subscribe(&markup_toolbar, |this, _, event: &MarkupStrokeChanged, cx| {
            // macOS stroke delegate: pen/highlighter colour, opacity, width.
            let color = event.color;
            let alpha = if event.highlighter { 0.5 } else { event.opacity };
            this.reader.update(cx, |reader, cx| {
                reader.set_draw_style(color, alpha, event.line_width, cx);
            });
            cx.notify();
        })
        .detach();
        cx.subscribe(&markup_toolbar, |this, _, event: &MarkupShapeChanged, cx| {
            // macOS shape delegate: border colour + line width (fill colour is
            // stored on the toolbar until shape fill persistence is wired).
            this.reader.update(cx, |reader, cx| {
                reader.set_draw_style(event.color, 1.0, event.line_width, cx);
            });
            let _ = event.fill;
            cx.notify();
        })
        .detach();
        cx.subscribe(&markup_toolbar, |this, _, event: &MarkupStampSelected, cx| {
            this.reader
                .update(cx, |reader, cx| reader.set_stamp_text(event.0.clone(), cx));
        })
        .detach();
        cx.subscribe(&markup_panel, |this, _, event: &MarkupRequested, cx| {
            this.reader.update(cx, |reader, cx| {
                reader.create_markup(
                    &event.selection,
                    arc_pdf_core::MarkupStyle {
                        subtype: event.subtype,
                        color: arc_pdf_core::MarkupStyle::default().color,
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
        cx.subscribe(&ai_panel, |this, _, event: &crate::ai_panel::AiPanelEvent, cx| {
            match event {
                crate::ai_panel::AiPanelEvent::GoToPage(page) => {
                    this.reader.update(cx, |reader, cx| reader.go_to_page(page.saturating_sub(1), cx));
                }
                crate::ai_panel::AiPanelEvent::InsertOutline { .. } => {
                    // Outline insertion requires creating bookmarks via the actor;
                    // the panel emits this after user confirmation.
                }
            }
        })
        .detach();
        reader.update(cx, |reader, cx| reader.observe_navigation(&navigation, cx));
        navigation.update(cx, |nav, cx| nav.observe_pdf_view(&reader, cx));
        let navigation_weak = navigation.downgrade();
        let actor_for_open = actor.clone();
        let open_path = path.clone();
        let reader_weak = reader.downgrade();
        cx.spawn(async move |_, cx| {
            if let Ok(Ok(info)) = actor_for_open.open(open_path).await {
                if let Some(reader) = reader_weak.upgrade() {
                    cx.update_entity(&reader, |view, cx| view.set_document(info.page_sizes, cx));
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
            sidebar_open,
            sidebar_glass: Default::default(),
            sidebar_anim: None,
            sidebar_restored_width: px(sidebar_width_pt),
            inspector_glass: crate::platform::NativeSidebarGlass::right(),
            inspector_anim: None,
            inspector_visible_width: px(0.),
            inspector_open: false,
            pages_view_active: false,
            pages_closing: false,
            page_selection: PageSelection::new(),
            pages_error: None,
            pages_scroll_handle: ScrollHandle::new(),
            pages_transition: None,
            pages_transition_token: 0,
            pages_overlay_width: px(0.),
            pages_viewport_height: px(0.),
            pages_more_open: false,
            tools_popover_open: false,
            sidebar_width: if sidebar_open { px(sidebar_width_pt) } else { px(0.) },
            inspector_width: px(crate::settings::pdf_inspector_width()),
            sidebar_drag: None,
            actor,
            reader,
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
            selected_image: None,
            image_drag: None,
            link_url: String::new(),
            link_panel_open: false,
            pending_link: None,
            markup_panel,
            markup_toolbar,
            markup_style: None,
            markup_opacity: 1.0,
            edit_toolbar,
            fillsign_toolbar,
            fillsign_draft: None,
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
                                    view.set_content_generation(report.snapshot.content_generation, cx);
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
            if let Some(ch) = event.keystroke.key_char.as_ref().and_then(|s| s.chars().next()) {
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
                    let edit = arc_pdf_core::FillSignEdit {
                        page: draft.page,
                        tool: draft.tool,
                        rect: draft.rect,
                        text: draft.text,
                        points: Vec::new(),
                        color: (0.05, 0.15, 0.75),
                        font_size: 16.0,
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
            if let Some(ch) = event.keystroke.key_char.as_ref().and_then(|s| s.chars().next()) {
                if !event.keystroke.modifiers.modified() {
                    if let Some(active) = self.fillsign_draft.as_mut() {
                        active.text.push(ch);
                    }
                    cx.notify();
                }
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
            if let Some(ch) = event.keystroke.key_char.as_ref().and_then(|s| s.chars().next()) {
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
            if event.keystroke.key_char.is_some()
                && !event.keystroke.modifiers.modified()
            {
                if let Some(ch) = event.keystroke.key_char.as_ref().and_then(|s| s.chars().next()) {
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
    pub     fn cancel_tool(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.close_annotation_panel(cx);
        if self.tools_popover_open {
            self.close_tools_popover(cx);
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
        self.selected_image = None;
        self.image_drag = None;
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
        let ended = self.reader.update(cx, |reader, _| reader.end_tool_session());
        if let Some((id, _command)) = ended {
            let actor = self.actor.clone();
            cx.spawn(async move |_, _| {
                let _ = actor.end_session(id).await;
            })
            .detach();
        }
        self.switch_tool(WorkMode::Read, ToolKind::Read, cx);
    }

    /// Begin a text-edit session on the current page. The text model is
    /// fetched on the actor (never synchronously on the UI thread) and used
    /// as the immutable baseline for the session.
    pub fn begin_text_edit(&mut self, cx: &mut Context<Self>) {
        if self.text_session.is_some() || self.text_session_id.is_some() {
            return;
        }
        let page = self.reader.read(cx).current_page();
        let actor = self.actor.clone();
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(before)) = actor.extract_text(arc_pdf_core::PageId(page as u32)).await else {
                return;
            };
            if before.characters.is_empty() {
                return;
            }
            let Ok(Ok(id)) = actor
                .begin_session(arc_pdf_runtime::EditCommand::EditText(Box::new(
                    arc_pdf_runtime::TextEdit {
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
                    window.text_session = Some(arc_pdf_view::TextEditSession::new(before));
                    window.text_session_id = Some(id);
                    // macOS TextEditSession.showFormatPanelOnStart: open the
                    // inspector only once a text session actually exists.
                    window.set_inspector_open(true, cx);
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

    /// Send one `before`→`after` step to the actor: write-back + `GenerateContent`
    /// + register one undo action, then adopt the new generation so stale tiles
    /// drop and the region repaints (macOS reflow/commit per keystroke).
    fn push_text_preview(&mut self, before: arc_pdf_core::TextModel, cx: &mut Context<Self>) {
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

    fn image_at(&self, event: &EditActionRequested) -> Option<(arc_pdf_core::PageId, usize)> {
        let page = arc_pdf_core::PageId(event.page as u32);
        let point = Vec2::new(event.x, event.y);
        self.image_objects.iter().find_map(|(key, edit)| {
            if key.0 != page
                || point.x < edit.rect.origin.x
                || point.x > edit.rect.origin.x + edit.rect.size.width
                || point.y < edit.rect.origin.y
                || point.y > edit.rect.origin.y + edit.rect.size.height
            {
                return None;
            }
            Some(*key)
        })
    }

    /// Axis-aligned bounds of a page object's unit-square matrix, including
    /// rotation and flips.
    fn object_rect(matrix: arc_pdf_engine::ObjectMatrix) -> Rect {
        let xs = [
            matrix.e,
            matrix.e + matrix.a,
            matrix.e + matrix.c,
            matrix.e + matrix.a + matrix.c,
        ];
        let ys = [
            matrix.f,
            matrix.f + matrix.b,
            matrix.f + matrix.d,
            matrix.f + matrix.b + matrix.d,
        ];
        let left = xs.iter().copied().fold(f32::INFINITY, f32::min);
        let top = ys.iter().copied().fold(f32::INFINITY, f32::min);
        let right = xs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let bottom = ys.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        Rect::new(left, top, right - left, bottom - top)
    }

    fn move_image(&mut self, event: &EditActionRequested, cx: &mut Context<Self>) {
        let Some((start, before)) = self.image_drag else {
            return;
        };
        let Some(key) = self.selected_image else {
            return;
        };
        let delta = Vec2::new(event.x - start.x, event.y - start.y);
        let candidate = arc_pdf_engine::translated(before, delta);
        let unsnapped = Self::object_rect(candidate);
        let snapped = self.reader.read(cx).snap_edit_rect(event.page, unsnapped);
        let correction = Vec2::new(
            snapped.origin.x - unsnapped.origin.x,
            snapped.origin.y - unsnapped.origin.y,
        );
        let after = arc_pdf_engine::translated(candidate, correction);
        let rect = Self::object_rect(after);
        let actor = self.actor.clone();
        let reader = self.reader.downgrade();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let _ = actor.set_object_matrix(key.0, key.1, after).await;
            if let (Some(this), Some(reader)) = (weak.upgrade(), reader.upgrade()) {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    if let Some(edit) = window.image_objects.get_mut(&key) {
                        edit.rect = rect;
                        edit.matrix = after;
                    }
                    cx.notify();
                });
                cx.update_entity(&reader, |view, cx| view.begin_content_reload(cx));
            }
        })
        .detach();
    }

    fn transform_selected_image(
        &mut self,
        transform: impl FnOnce(arc_pdf_engine::ObjectMatrix) -> arc_pdf_engine::ObjectMatrix,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.selected_image else {
            return;
        };
        let Some(edit) = self.image_objects.get(&key).cloned() else {
            return;
        };
        let after = transform(edit.matrix);
        if after == edit.matrix {
            return;
        }
        let rect = Self::object_rect(after);
        let actor = self.actor.clone();
        let reader = self.reader.downgrade();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let _ = actor.set_object_matrix(key.0, key.1, after).await;
            if let (Some(this), Some(reader)) = (weak.upgrade(), reader.upgrade()) {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    if let Some(edit) = window.image_objects.get_mut(&key) {
                        edit.rect = rect;
                        edit.matrix = after;
                    }
                    cx.notify();
                });
                cx.update_entity(&reader, |view, cx| view.begin_content_reload(cx));
            }
        })
        .detach();
    }

    fn remove_selected_image(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.selected_image.take() else {
            return;
        };
        let Some(edit) = self.image_objects.get(&key).cloned() else {
            return;
        };
        self.image_drag = None;
        let actor = self.actor.clone();
        let reader = self.reader.downgrade();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let _ = actor.remove_object(edit, key.1).await;
            if let (Some(this), Some(reader)) = (weak.upgrade(), reader.upgrade()) {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    window.image_objects.remove(&key);
                    cx.notify();
                });
                cx.update_entity(&reader, |view, cx| view.begin_content_reload(cx));
            }
        })
        .detach();
    }

    fn reorder_selected_image(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(key) = self.selected_image else {
            return;
        };
        let to = (key.1 as isize + delta).max(0) as usize;
        if to == key.1 {
            return;
        }
        let rekeyed: Vec<_> = self
            .image_objects
            .iter()
            .filter(|(other, _)| other.0 == key.0)
            .map(|(other, edit)| {
                let index = other.1;
                let next = if index == key.1 {
                    to
                } else if key.1 < index && index <= to {
                    index - 1
                } else if to <= index && index < key.1 {
                    index + 1
                } else {
                    index
                };
                ((key.0, next), edit.clone())
            })
            .collect();
        for (other, _) in rekeyed.iter() {
            self.image_objects.remove(other);
        }
        for (other, edit) in rekeyed {
            self.image_objects.insert(other, edit);
        }
        self.selected_image = Some((key.0, to));
        self.image_drag = None;
        let actor = self.actor.clone();
        let reader = self.reader.downgrade();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let _ = actor.reorder_object(key.0, key.1, to).await;
            if let (Some(this), Some(reader)) = (weak.upgrade(), reader.upgrade()) {
                cx.update_entity(&this, |_, cx| cx.notify());
                cx.update_entity(&reader, |view, cx| view.begin_content_reload(cx));
            }
        })
        .detach();
    }

    /// Image tool click: pick a JPEG/PNG, then insert it as a page object at
    /// the clicked position with a default 160x120pt frame.
    fn begin_image_edit(&mut self, event: &EditActionRequested, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose an image".into()),
            extensions: Some(vec!["jpg".into(), "jpeg".into(), "png".into()]),
        });
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        let reader = self.reader.downgrade();
        let page = arc_pdf_core::PageId(event.page as u32);
        let rect = Rect::new(event.x - 80.0, event.y - 60.0, 160.0, 120.0);
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(paths))) = prompt.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let edit = arc_pdf_engine::ImageEdit {
                page,
                path,
                rect,
                matrix: arc_pdf_engine::matrix_for_rect(rect),
            };
            let Ok(Ok(Some(index))) = actor.create_image(edit.clone()).await else {
                return;
            };
            if let (Some(this), Some(reader)) = (weak.upgrade(), reader.upgrade()) {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    window.image_objects.insert((page, index), edit);
                    cx.notify();
                });
                cx.update_entity(&reader, |view, cx| view.begin_content_reload(cx));
            }
        })
        .detach();
    }

    /// Link tool click: capture the page point and open the URL draft panel.
    /// Typing updates the buffer; Enter creates the annotation, Esc cancels.
    fn begin_link_edit(&mut self, event: &EditActionRequested, cx: &mut Context<Self>) {
        if self.link_url.is_empty() {
            self.link_url = "https://".to_string();
        }
        self.pending_link = Some((arc_pdf_core::PageId(event.page as u32), Vec2::new(event.x, event.y)));
        self.link_panel_open = true;
        cx.notify();
    }

    fn cancel_link_edit(&mut self, cx: &mut Context<Self>) {
        if !self.link_panel_open && self.pending_link.is_none() {
            return;
        }
        self.link_panel_open = false;
        self.pending_link = None;
        self.link_url.clear();
        cx.notify();
    }

    fn commit_link_edit(&mut self, cx: &mut Context<Self>) {
        let Some((page, point)) = self.pending_link.take() else {
            self.link_panel_open = false;
            return;
        };
        let url = std::mem::take(&mut self.link_url);
        self.link_panel_open = false;
        cx.notify();
        if url.is_empty() || url == "https://" {
            return;
        }
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        let reader = self.reader.downgrade();
        let edit = AnnotationEdit {
            page,
            kind: AnnotationKind::Link,
            rect: Rect::new(point.x - 60.0, point.y - 10.0, 120.0, 20.0),
            points: Vec::new(),
            color: (0.2, 0.45, 0.95),
            opacity: 1.0,
            line_width: 1.0,
            contents: url,
        };
        cx.spawn(async move |_, cx| {
            let _ = actor.create_annotation(edit).await;
            if let Some(reader) = reader.upgrade() {
                cx.update_entity(&reader, |view, cx| view.begin_content_reload(cx));
            }
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |_, cx| cx.notify());
            }
        })
        .detach();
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
            // macOS TextEditSession.hideFormatPanel: close the inspector when
            // the session ends (Enter/Esc/click outside).
            self.set_inspector_open(false, cx);
        }
    }

    /// Switch the active tool through the Swift tool-switch order: compute
    /// the receipt on the view, commit any active session on the actor, then
    /// activate the new tool and refresh the generation snapshot.
    fn switch_tool(&mut self, mode: WorkMode, tool: ToolKind, cx: &mut Context<Self>) {
        self.close_annotation_panel(cx);
        // macOS EditController.deactivate(): leaving Edit hides the format panel.
        if mode != WorkMode::Edit {
            self.set_inspector_open(false, cx);
        }
        let reader = self.reader.clone();
        // Swift `switchToTool` calls `commitAllActiveSessions()` first: pen
        // strokes stay as draft layers until this boundary.
        self.flush_boundary(cx);
        if !matches!(tool, ToolKind::Image) {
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
        let (receipt, sessions) =
            reader.update(cx, |reader, _| reader.switch_tool(mode, tool));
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
                self.reader
                    .update(cx, |reader, cx| reader.set_draw_style((0.0, 0.0, 0.0), 1.0, 2.0, cx));
                ToolKind::InkPen
            }
            MarkupTool::Highlighter => {
                self.reader.update(cx, |reader, cx| {
                    reader.set_draw_style((1.0, 0.84, 0.0), 0.5, 20.0, cx)
                });
                ToolKind::InkHighlighter
            }
            MarkupTool::Rectangle
            | MarkupTool::Circle
            | MarkupTool::Line
            | MarkupTool::Arrow => {
                self.reader
                    .update(cx, |reader, cx| reader.set_draw_style((0.9, 0.2, 0.2), 1.0, 2.0, cx));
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
        self.markup_toolbar.update(cx, |toolbar, cx| toolbar.select(tool, cx));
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
        let count = self.reader.read(cx).page_count();
        self.navigation.update(cx, |navigation, cx| {
            for index in 0..count {
                navigation.request_thumbnail(index, cx);
            }
        });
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
            size: size(
                item_width,
                px(item_width.as_f32() * PAGES_ASPECT),
            ),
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
        let row_top = PAGES_INSET_Y.as_f32()
            + row as f32 * (item_height.as_f32() + PAGES_GAP.as_f32());
        // The toolbar floats above the collection view, exactly like macOS;
        // the collection still occupies the full workspace height.
        let viewport = self.pages_viewport_height.as_f32().max(1.0);
        let max_offset = (self.pages_content_height(page_count).as_f32() - viewport).max(0.0);
        let offset =
            (row_top + item_height.as_f32() * 0.5 - viewport * 0.5).clamp(0.0, max_offset);
        self.pages_scroll_handle
            .set_offset(point(px(0.), px(-offset)));
    }

    /// `PagesTransitionCoordinator.playShow/playDismiss`: the visible reader
    /// pages fly to/from their grid thumbnail frames while the grid fades.
    fn begin_pages_transition(
        &mut self,
        kind: PagesTransitionKind,
        cx: &mut Context<Self>,
    ) {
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
                        transition.token == token
                            && transition.kind == PagesTransitionKind::Dismiss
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
                            this.pages_error = None;
                        }
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn perform_pages_toolbar_action(
        &mut self,
        action: PagesToolbarAction,
        cx: &mut Context<Self>,
    ) {
        self.pages_more_open = false;
        self.pages_error = None;
        match action {
            PagesToolbarAction::Rotate => self.rotate_selected_page(cx),
            PagesToolbarAction::Delete => self.delete_selected_page(cx),
            PagesToolbarAction::Exit => self.exit_pages_mode_if_needed(cx),
            // These delegates exist in `PagesToolbarController`, but the
            // underlying PageOrganizerModel/PageClipboard/PageExporter have not
            // been ported yet. Keep the macOS-enabled states and surface the
            // missing operation instead of silently doing nothing.
            PagesToolbarAction::Insert
            | PagesToolbarAction::Append
            | PagesToolbarAction::Copy
            | PagesToolbarAction::Paste
            | PagesToolbarAction::Extract => {
                self.pages_error = Some(tr("pageOperation.error.notMigrated").into_owned());
                cx.notify();
            }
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

    fn pages_toolbar_tooltip(label: String) -> impl Fn(&mut Window, &mut App) -> AnyView {
        move |_, cx| {
            let label = SharedString::from(label.clone());
            cx.new(|_| PagesToolbarTooltip { label }).into()
        }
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
        div()
            .group(hover_group.clone())
            .id(action.id())
            .h_full()
            .px(px(6.))
            .flex()
            .items_center()
            .tooltip_show_delay(Duration::ZERO)
            .tooltip(Self::pages_toolbar_tooltip(label.clone()))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(enabled, |button| {
                button.cursor_pointer().on_click(cx.listener(
                    move |this, _, _, cx| this.perform_pages_toolbar_action(action, cx),
                ))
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
                            .child(label),
                    ),
            )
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
                    .tooltip_show_delay(Duration::ZERO)
                    .tooltip(Self::pages_toolbar_tooltip(
                        tr("toolbar.more").into_owned(),
                    ))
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
        div()
            .id("pages-toolbar-more-menu")
            .absolute()
            .top(px(46.))
            .right(px(0.))
            .min_w(px(168.))
            .p(px(4.))
            .flex()
            .flex_col()
            .rounded(px(6.))
            .bg(if dark { rgb(0x2C2C2E) } else { rgb(0xFFFFFF) })
            .border_1()
            .border_color(if dark { rgb(0x3B3B3D) } else { rgb(0xD6D6D8) })
            .shadow(small_shadow())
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
        let has_clipboard = false;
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

    fn set_pages_error(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.pages_error = Some(tr(key).into_owned());
        cx.notify();
    }

    /// Rebuild the document after a structural page change, matching macOS's
    /// `.pagesStructureDidChange`: new page count, fresh thumbnails and a new
    /// generation so every tile is re-rendered.
    fn reload_page_structure(&mut self, cx: &mut Context<Self>) {
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(info)) = actor.metadata().await else {
                return;
            };
            let generation = actor
                .edit_snapshot()
                .await
                .ok()
                .and_then(Result::ok)
                .map(|snapshot| snapshot.content_generation);
            let page_count = info.page_sizes.len();
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    let reader = window.reader.clone();
                    let sizes = info.page_sizes.clone();
                    reader.update(cx, |view, cx| {
                        view.set_document(sizes, cx);
                        if let Some(generation) = generation {
                            view.set_content_generation(generation, cx);
                        }
                    });
                    window.navigation.update(cx, |navigation, cx| {
                        navigation.observe_pdf_view(&reader, cx);
                        for index in 0..page_count {
                            navigation.request_thumbnail(index, cx);
                        }
                    });
                    window.page_selection.clamp(page_count);
                    window.pages_error = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn rotate_selected_page(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected_page_index() else {
            return;
        };
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let ok = matches!(actor.rotate_page(index).await, Ok(Ok(true)));
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    if ok {
                        window.reload_page_structure(cx);
                    } else {
                        window.set_pages_error("pageOperation.error.operationFailed", cx);
                    }
                });
            }
        })
        .detach();
    }

    fn delete_selected_page(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected_page_index() else {
            return;
        };
        if self.reader.read(cx).page_count() <= 1 {
            self.set_pages_error("pageOperation.error.cannotDeleteAllPages", cx);
            return;
        }
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let ok = matches!(actor.delete_page(index).await, Ok(Ok(true)));
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    if ok {
                        window.reload_page_structure(cx);
                    } else {
                        window.set_pages_error("pageOperation.error.operationFailed", cx);
                    }
                });
            }
        })
        .detach();
    }

    /// Kept for the upcoming drag-reorder path; PagesToolbarController itself
    /// has no move-left/right buttons, so it is not reachable from the toolbar.
    #[allow(dead_code)]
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
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let ok = matches!(actor.move_page(from, to as usize).await, Ok(Ok(true)));
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    if ok {
                        window.page_selection.select_single(to as usize);
                        window.reload_page_structure(cx);
                    } else {
                        window.set_pages_error("pageOperation.error.operationFailed", cx);
                    }
                });
            }
        })
        .detach();
    }

    fn set_fillsign_tool(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.close_tools_popover(cx);
        if self.reader.read(cx).work_mode() == WorkMode::FillSign {
            self.switch_tool(WorkMode::Read, ToolKind::Read, cx);
            return;
        }
        let selected = self.fillsign_toolbar.read(cx).selected();
        self.switch_tool(WorkMode::FillSign, selected.view_tool(), cx);
    }

    /// Route a Fill & Sign gesture: form-field focus, content draft, or an
    /// inked signature committed on mouse-up.
    fn on_fillsign_action(&mut self, event: &FillSignActionRequested, cx: &mut Context<Self>) {
        if event.tool == ToolKind::Read {
            if event.phase == EditPhase::Down {
                self.begin_form_field(
                    arc_pdf_core::PageId(event.page as u32),
                    Vec2::new(event.x, event.y),
                    cx,
                );
            }
            return;
        }
        if event.tool == ToolKind::FillSignature {
            if event.phase == EditPhase::Up && event.points.len() >= 2 {
                let (rect, points) = ink_bounds(&event.points);
                let edit = arc_pdf_core::FillSignEdit {
                    page: arc_pdf_core::PageId(event.page as u32),
                    tool: arc_pdf_core::FillSignTool::Signature,
                    rect,
                    text: String::new(),
                    points,
                    color: (0.05, 0.15, 0.75),
                    font_size: 16.0,
                };
                self.commit_fillsign_edit(edit, cx);
            }
            return;
        }
        if event.phase != EditPhase::Down {
            return;
        }
        let Some(tool) = tool_for_kind(event.tool) else {
            return;
        };
        let size = match tool {
            arc_pdf_core::FillSignTool::Check | arc_pdf_core::FillSignTool::Cross => (36.0, 36.0),
            arc_pdf_core::FillSignTool::Stamp => (140.0, 44.0),
            arc_pdf_core::FillSignTool::Date => (120.0, 28.0),
            arc_pdf_core::FillSignTool::Text => (180.0, 28.0),
            arc_pdf_core::FillSignTool::Signature => (180.0, 44.0),
        };
        let text = match tool {
            arc_pdf_core::FillSignTool::Date => today_string(),
            other => other.default_text().to_string(),
        };
        self.fillsign_draft = Some(FillSignDraft {
            tool,
            page: arc_pdf_core::PageId(event.page as u32),
            rect: Rect::new(event.x, event.y, size.0, size.1),
            text,
        });
        cx.notify();
    }

    fn begin_form_field(&mut self, page: arc_pdf_core::PageId, point: Vec2, cx: &mut Context<Self>) {
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(info))) = actor.form_field_at(page, point).await else {
                return;
            };
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    window.active_form_field = Some(FormFieldFocus {
                        page,
                        point,
                        value: info.value,
                        rect: info.rect,
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Write the focused widget's current value through the PDFium bridge.
    fn commit_form_field(&mut self, cx: &mut Context<Self>) {
        let Some(field) = self.active_form_field.clone() else {
            return;
        };
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(_)) = actor
                .set_form_field_value(field.page, field.point, field.value.clone())
                .await
            else {
                return;
            };
            let snapshot = actor.edit_snapshot().await.ok().and_then(Result::ok);
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    if let Some(snapshot) = snapshot {
                        window.reader.update(cx, |reader, cx| {
                            reader.set_content_generation(snapshot.content_generation, cx);
                        });
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Write one committed Fill & Sign edit through the actor, then refresh the
    /// generation snapshot so tiles and annotation layers repaint.
    fn commit_fillsign_edit(&mut self, edit: arc_pdf_core::FillSignEdit, cx: &mut Context<Self>) {
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(_))) = actor.create_fill_sign(edit).await else {
                return;
            };
            let snapshot = actor.edit_snapshot().await.ok().and_then(Result::ok);
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| {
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
                });
            }
        })
        .detach();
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
            "context-lookup" => {
                #[cfg(target_os = "macos")]
                if let Some(text) = text {
                    crate::platform::native_lookup(&text);
                }
            }
            "context-translate" => {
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
                self.reader.update(cx, |reader, cx| reader.set_fit_width(cx));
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
                match actor.extract_text(arc_pdf_core::PageId(page as u32)).await {
                    Ok(Ok(model)) => {
                        let text: String = model.characters.iter().map(|c| c.semantic_text.as_str()).collect();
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
            self.ai_panel.update(cx, |panel, cx| panel.set_document(document_id, cx));
            self.prefetch_ai_page_texts(cx);
            self.sidebar_open = true;
            let target = self.sidebar_restored_width.max(px(300.));
            self.sidebar_width = target;
            self.sidebar_anim = None;
            crate::settings::set_pdf_sidebar(true, target.into());
        }
        cx.notify();
    }

    fn pane(&self, drag: PaneDrag, label: &str, width: Pixels, open: bool, dark: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let detail = if drag == PaneDrag::Inspector {
            self.selected_annotation
                .map(|selection| format!("Annotation p.{} #{}", selection.page.0 + 1, selection.index))
                .unwrap_or_else(|| label.to_string())
        } else {
            label.to_string()
        };
        let pane = div()
            .h_full()
            .w(width)
            .flex_shrink_0()
            // Let the native glass show through, like the navigation sidebar;
            // a painted fill here would hide the material beneath GPUI.
            .bg(if drag == PaneDrag::Inspector
                && crate::platform::NativeSidebarGlass::supported()
            {
                hsla(0.0, 0.0, 0.0, 0.0)
            } else if drag == PaneDrag::Inspector {
                hsla(0.0, 0.0, 0.11, 0.96)
            } else {
                hsla(0.0, 0.0, 0.13, 0.96)
            })
            .child(
                if drag == PaneDrag::Inspector && self.text_session.is_some() {
                    // In Edit mode the inspector hosts the text format panel.
                    self.render_text_format_panel(dark, cx)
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

    fn resize_strip(&self, drag: PaneDrag, dark: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let accent = if dark { rgb(0x0A84FF) } else { rgb(0x007AFF) };
        div()
            .id(drag.id())
            .group(drag.id())
            .absolute()
            .top(px(0.))
            .bottom(px(0.))
            .left(if drag == PaneDrag::Sidebar {
                self.sidebar_width - px(7.)
            } else {
                px(0.)
            })
            .right(if drag == PaneDrag::Inspector {
                self.inspector_width - px(7.)
            } else {
                px(0.)
            })
            .w(px(15.))
            .cursor_col_resize()
            // Hidden like the Library split: only hover or drag paints the line.
            .child(
                div()
                    .absolute()
                    .top(px(0.))
                    .bottom(px(0.))
                    .left(px(6.))
                    .w(px(2.))
                    .rounded(px(1.))
                    .when(self.sidebar_drag == Some(drag), |line| line.bg(accent))
                    .group_hover(drag.id(), move |line| line.bg(accent)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _window, cx| {
                    this.sidebar_drag = Some(drag);
                    cx.notify();
                }),
            )
    }

    /// Right-inspector content in Edit mode, mirroring macOS
    /// `TextFormatPanelController` (7 control groups, 16pt content inset).
    /// Desktop 1–15 icon, tinted the way `createIconButton` tints its NSImage.
    fn tf_icon(index: usize, color: Hsla, size: Pixels) -> Svg {
        svg().data(TF_ICON_SVGS[index - 1]).size(size).text_color(color)
    }

    /// Apply one `StepperInputView` increment with the Swift min/max values.
    fn tf_apply_step(&mut self, step: TfStep, cx: &mut Context<Self>) {
        match step {
            TfStep::FontSize(delta) => {
                let size = (self.text_size_of_caret() + delta).clamp(6.0, 200.0);
                self.set_text_font_size(size, cx);
            }
            TfStep::LineSpacing(delta) => {
                self.text_format.line_spacing =
                    (self.text_format.line_spacing + delta).clamp(0.5, 10.0);
            }
            TfStep::ParagraphAfter(delta) => {
                self.text_format.paragraph_after =
                    (self.text_format.paragraph_after + delta).clamp(0.0, 200.0);
            }
            TfStep::CharacterSpacing(delta) => {
                self.text_format.character_spacing =
                    (self.text_format.character_spacing + delta).clamp(-100.0, 200.0);
            }
        }
        cx.notify();
    }

    /// 56×28 `StatefulIconButton`, matching the Swift equal-spacer icon rows.
    fn tf_icon_button(
        id: &'static str,
        icon: usize,
        active: bool,
        action: TfAction,
        fg: Hsla,
        accent: Hsla,
        surface: Hsla,
        border: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(SharedString::from(id))
            .w(px(56.))
            .h(px(28.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .bg(if active { accent } else { surface })
            .border_1()
            .border_color(border)
            .cursor_pointer()
            // StatefulIconButton paints a 20% light-gray rounded wash on hover
            // (and when selected); keep the accent visible for active toggles.
            .hover(move |style| style.bg(if active { accent } else { TF_HOVER_BG }))
            .on_click(cx.listener(move |this, _, _, cx| {
                match action {
                    TfAction::Align(alignment) => this.text_format.alignment = alignment,
                    TfAction::Bold => this.text_format.bold = !this.text_format.bold,
                    TfAction::Italic => this.text_format.italic = !this.text_format.italic,
                    TfAction::Superscript => {
                        this.text_format.superscript = !this.text_format.superscript;
                        if this.text_format.superscript {
                            this.text_format.subscript = false;
                        }
                    }
                    TfAction::Subscript => {
                        this.text_format.subscript = !this.text_format.subscript;
                        if this.text_format.subscript {
                            this.text_format.superscript = false;
                        }
                    }
                    // Z-order has no PDF-engine command yet; the macOS panel
                    // exposes the four controls, so keep them present.
                    TfAction::BringToFront
                    | TfAction::BringForward
                    | TfAction::SendBackward
                    | TfAction::SendToBack => {}
                }
                cx.notify();
            }))
            .child(Self::tf_icon(
                icon,
                if active { hsla(0., 0., 1., 1.) } else { fg },
                px(20.),
            ))
            .into_any_element()
    }

    /// `StepperInputView`: 80×28/30 field with a paired up/down stepper.
    fn tf_stepper(
        id: &'static str,
        value: String,
        height: Pixels,
        up: TfStep,
        down: TfStep,
        fg: Hsla,
        surface: Hsla,
        border: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let up_id: SharedString = format!("{id}-up").into();
        let down_id: SharedString = format!("{id}-down").into();
        div()
            .w(px(80.))
            .h(height)
            .flex()
            .items_center()
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .bg(surface)
            .child(
                div()
                    .flex_1()
                    .pl(px(8.))
                    .text_size(px(13.))
                    .text_color(fg)
                    .child(SharedString::from(value)),
            )
            .child(
                div()
                    .w(px(16.))
                    .h_full()
                    .mr(px(4.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .id(up_id)
                            .h(px(10.))
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(8.))
                            .text_color(fg)
                            .rounded(px(2.))
                            .cursor_pointer()
                            .hover(|style| style.bg(TF_HOVER_BG))
                            .on_click(cx.listener(move |this, _, _, cx| this.tf_apply_step(up, cx)))
                            .child("▲"),
                    )
                    .child(
                        div()
                            .id(down_id)
                            .h(px(10.))
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(8.))
                            .text_color(fg)
                            .rounded(px(2.))
                            .cursor_pointer()
                            .hover(|style| style.bg(TF_HOVER_BG))
                            .on_click(cx.listener(move |this, _, _, cx| this.tf_apply_step(down, cx)))
                            .child("▼"),
                    ),
            )
            .into_any_element()
    }

    /// One 32pt spacing row: 16pt icon, 6pt gap, 13pt label, 80×28 stepper.
    fn tf_spacing_row(
        &self,
        id: &'static str,
        icon: usize,
        label: &'static str,
        value: String,
        up: TfStep,
        down: TfStep,
        fg: Hsla,
        muted: Hsla,
        surface: Hsla,
        border: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .h(px(32.))
            .w_full()
            .flex()
            .items_center()
            .child(Self::tf_icon(icon, muted, px(16.)))
            .gap(px(6.))
            .child(div().text_size(px(13.)).text_color(fg).child(label))
            .child(
                div().flex_1().child(Self::tf_stepper(
                    id, value, px(28.), up, down, fg, surface, border, cx,
                )),
            )
            .into_any_element()
    }

    /// Strict transcription of macOS `TextFormatPanelController.setupLayout`:
    /// 16pt outer inset, 12pt between ordinary sections, 16pt around dividers,
    /// and the same control sizes / icon order.
    fn render_text_format_panel(&self, dark: bool, cx: &mut Context<Self>) -> AnyElement {
        let fg: Hsla = if dark { rgb(0xE7E7E7).into() } else { rgb(0x1D1D1F).into() };
        let muted: Hsla = if dark { rgb(0x98989D).into() } else { rgb(0x6B7380).into() };
        let border: Hsla = if dark { rgb(0x434343).into() } else { rgb(0xC9CDD4).into() };
        let accent: Hsla = if dark { rgb(0x0A84FF).into() } else { rgb(0x007AFF).into() };
        let surface: Hsla = if dark { rgb(0x2E2E2E).into() } else { rgb(0xFFFFFF).into() };
        let separator: Hsla = if dark { rgb(0x3B3B3D).into() } else { rgb(0xD6D6D8).into() };

        // TextFormatPanelController.updatePanelState(): font comes from the
        // character at the caret, falling back to a placeholder.
        let (font_name, font_size) = self
            .text_session
            .as_ref()
            .and_then(|session| {
                let character = session.current().characters.get(self.text_caret)?;
                Some((character.font_name.clone(), character.font_size))
            })
            .unwrap_or_else(|| ("—".into(), 12.0));
        let fmt = self.text_format.clone();

        let heading = |title: &'static str, height: Pixels| {
            div()
                .h(height)
                .flex()
                .items_center()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted)
                .child(title)
        };
        // 9pt wrapper + global 12pt gap gives the Swift 16pt around a divider.
        let divider = || {
            div()
                .h(px(9.))
                .w_full()
                .flex()
                .items_center()
                .child(div().h(px(1.)).w_full().bg(separator))
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .px(px(16.))
            .pt(px(16.))
            .pb(px(36.))
            .gap(px(12.))
            // Section 2: Format heading (20pt, 12pt medium, hardcoded gray).
            .child(heading("Format", px(20.)))
            // Section 3: font dropdown + 80×30 stepper, 8pt gap.
            .child(
                div()
                    .h(px(30.))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("tf-font-select")
                            .flex_1()
                            .h(px(30.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(border)
                            .bg(surface)
                            .text_size(px(13.))
                            .text_color(fg)
                            .hover(|style| style.bg(TF_HOVER_BG))
                            .child(SharedString::from(font_name))
                            .child(svg().data(PDF_CHEVRON_SVG).size(px(12.)).text_color(muted)),
                    )
                    .child(Self::tf_stepper(
                        "tf-font-size",
                        format!("{:.0}", font_size),
                        px(30.),
                        TfStep::FontSize(1.),
                        TfStep::FontSize(-1.),
                        fg,
                        surface,
                        border,
                        cx,
                    )),
            )
            // Section 4: ColorSwatchRowView.defaultFormatPanel (24pt circles).
            .child(
                div()
                    .h(px(40.))
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .children(
                        [
                            hsla(0.07, 0., 0., 1.),
                            hsla(0.60, 0., 0., 1.),
                            hsla(0.92, 0.27, 0.27, 1.),
                            hsla(0.20, 0.60, 0.95, 1.),
                            hsla(0.18, 0.75, 0.45, 1.),
                            hsla(0.98, 0.75, 0.15, 1.),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(i, color)| {
                            div()
                                .id(SharedString::from(format!("tf-color-{i}")))
                                .w(px(24.))
                                .h(px(24.))
                                .rounded_full()
                                .border_1()
                                .border_color(border)
                                .bg(color)
                                .cursor_pointer()
                                .hover(move |style| style.border_color(accent))
                        })
                        .chain(std::iter::once(
                            div()
                                .id("tf-color-custom")
                                .w(px(24.))
                                .h(px(24.))
                                .rounded_full()
                                .border_1()
                                .border_color(border)
                                .bg(hsla(0.55, 0.35, 0.95, 1.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(8.))
                                .text_color(rgb(0xFFFFFF))
                                .cursor_pointer()
                                .hover(|style| style.border_color(accent))
                                .child("⌄"),
                        )),
                    ),
            )
            // Section 5: alignment icons 1–4, 56×28 with equal spacers.
            .child(
                div()
                    .h(px(32.))
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .children([
                        Self::tf_icon_button(
                            "tf-align-left", 1, fmt.alignment == TextAlignment::Left,
                            TfAction::Align(TextAlignment::Left), fg, accent, surface, border, cx,
                        ),
                        Self::tf_icon_button(
                            "tf-align-center", 2, fmt.alignment == TextAlignment::Center,
                            TfAction::Align(TextAlignment::Center), fg, accent, surface, border, cx,
                        ),
                        Self::tf_icon_button(
                            "tf-align-right", 3, fmt.alignment == TextAlignment::Right,
                            TfAction::Align(TextAlignment::Right), fg, accent, surface, border, cx,
                        ),
                        Self::tf_icon_button(
                            "tf-align-justify", 4, fmt.alignment == TextAlignment::Justify,
                            TfAction::Align(TextAlignment::Justify), fg, accent, surface, border, cx,
                        ),
                    ]),
            )
            // Section 6: B / I / superscript / subscript, icons 5–8.
            .child(
                div()
                    .h(px(32.))
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .children([
                        Self::tf_icon_button(
                            "tf-bold", 5, fmt.bold, TfAction::Bold,
                            fg, accent, surface, border, cx,
                        ),
                        Self::tf_icon_button(
                            "tf-italic", 6, fmt.italic, TfAction::Italic,
                            fg, accent, surface, border, cx,
                        ),
                        Self::tf_icon_button(
                            "tf-superscript", 7, fmt.superscript, TfAction::Superscript,
                            fg, accent, surface, border, cx,
                        ),
                        Self::tf_icon_button(
                            "tf-subscript", 8, fmt.subscript, TfAction::Subscript,
                            fg, accent, surface, border, cx,
                        ),
                    ]),
            )
            .child(divider())
            // Sections 7–9: spacing rows, icons 9–11.
            .child(self.tf_spacing_row(
                "tf-line-spacing", 9, "Line Spacing",
                format!("{:.1}", fmt.line_spacing),
                TfStep::LineSpacing(0.1), TfStep::LineSpacing(-0.1),
                fg, muted, surface, border, cx,
            ))
            .child(self.tf_spacing_row(
                "tf-paragraph-spacing", 10, "Paragraph After Spacing",
                format!("{:.0}", fmt.paragraph_after),
                TfStep::ParagraphAfter(1.), TfStep::ParagraphAfter(-1.),
                fg, muted, surface, border, cx,
            ))
            .child(self.tf_spacing_row(
                "tf-character-spacing", 11, "Character Spacing",
                format!("{:.1}", fmt.character_spacing),
                TfStep::CharacterSpacing(0.1), TfStep::CharacterSpacing(-0.1),
                fg, muted, surface, border, cx,
            ))
            .child(divider())
            // Arrange Objects: 17pt heading, 10pt gap, icons 12–15.
            .child(
                div().w_full()
                    .child(heading("Arrange Objects", px(17.)))
                    .child(
                        div()
                            .mt(px(10.))
                            .h(px(28.))
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .children([
                                Self::tf_icon_button(
                                    "tf-bring-front", 12, false, TfAction::BringToFront,
                                    fg, accent, surface, border, cx,
                                ),
                                Self::tf_icon_button(
                                    "tf-bring-forward", 13, false, TfAction::BringForward,
                                    fg, accent, surface, border, cx,
                                ),
                                Self::tf_icon_button(
                                    "tf-send-backward", 14, false, TfAction::SendBackward,
                                    fg, accent, surface, border, cx,
                                ),
                                Self::tf_icon_button(
                                    "tf-send-back", 15, false, TfAction::SendToBack,
                                    fg, accent, surface, border, cx,
                                ),
                            ]),
                    ),
            )
            .into_any_element()
    }

    fn panel_button(id: &'static str, label: &'static str) -> Stateful<Div> {
        div()
            .id(id)
            .px(px(8.))
            .py(px(4.))
            .rounded(px(4.))
            .bg(hsla(0.0, 0.0, 0.55, 0.35))
            .cursor_pointer()
            .hover(|style| style.bg(hsla(0.0, 0.0, 0.75, 0.45)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(label)
    }

    fn annotation_color_row(
        &self,
        prefix: &str,
        _border: Hsla,
        cx: &mut Context<Self>,
    ) -> Div {
        self.annotation_color_row_with_ring(prefix, hsla(0.0, 0.0, 0.667, 0.5), cx)
    }

    fn annotation_color_row_with_ring(
        &self,
        prefix: &str,
        selection_ring: Hsla,
        cx: &mut Context<Self>,
    ) -> Div {
        // macOS `Constants.defaultColors` (annotationPanel swatch row).
        const COLORS: [(f32, f32, f32); 6] = [
            (1.0, 0.835, 0.333),  // #FFD543
            (1.0, 0.604, 0.180),  // #FF9A2E
            (1.0, 0.376, 0.376),  // #FF6060
            (0.502, 0.804, 0.231), // #80CD3B
            (0.792, 0.671, 0.976), // #CAABF9
            (0.110, 0.761, 1.0),  // #1CC2FF
        ];
        let current = self
            .annotation_panel
            .as_ref()
            .map(|panel| panel.snapshot.color);
        // ColorSwatchRowView.configure uses a 0.01 sRGB tolerance; a colour
        // that matches no preset selects the custom swatch instead.
        let selected_index = current.and_then(|c| {
            COLORS.iter().position(|v| {
                (c.0 - v.0).abs() < 0.01
                    && (c.1 - v.1).abs() < 0.01
                    && (c.2 - v.2).abs() < 0.01
            })
        });
        let custom_color = if selected_index.is_none() { current } else { None };
        let hex = |c: (f32, f32, f32)| -> u32 {
            (((c.0 * 255.).round() as u32) << 16)
                | (((c.1 * 255.).round() as u32) << 8)
                | ((c.2 * 255.).round() as u32)
        };
        // macOS selection ring: 3pt outside the 22pt circle, not inside it.
        // NotePanel uses white; other annotation panels use lightGray @ 0.5.
        let outside_ring = || {
            div()
                .absolute()
                .left(px(-3.))
                .top(px(-3.))
                .w(px(28.))
                .h(px(28.))
                .rounded_full()
                .border(px(3.))
                .border_color(selection_ring)
        };
        // ColorSwatchRowView(.annotationPanel): 6 preset circles + custom color
        // button, horizontal padding 12, equal spacers between items.
        let row = div().flex().flex_row().items_center().h(px(40.)).px(px(12.));
        let mut row = row;
        let add_swatch = |row: Div, index: usize, color: (f32, f32, f32)| -> Div {
            let id: SharedString = format!("{prefix}-{index}").into();
            let value = color;
            let mut item = div()
                .id(ElementId::Name(id))
                .w(px(22.))
                .h(px(22.))
                .relative()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.apply_annotation_color(value, cx);
                }));
            if selected_index == Some(index) {
                item = item.child(outside_ring());
            }
            item = item.child(
                div()
                    .absolute()
                    .left(px(0.))
                    .top(px(0.))
                    .w(px(22.))
                    .h(px(22.))
                    .rounded_full()
                    .bg(rgb(hex(value))),
            );
            row.child(item)
        };
        for (index, color) in COLORS.iter().enumerate() {
            row = add_swatch(row, index, *color);
            // Equal spacer between items (macOS uses flexible spacers).
            row = row.child(div().flex_1().h(px(1.)));
        }
        // Custom color button: unselected shows the rainbow gradient; a chosen
        // custom color shows a solid circle, the selection ring and the arrow.
        // Clicking currently keeps the existing colour; a native NSColorPanel
        // is outside GPUI's scope.
        let mut custom = div()
            .id(ElementId::Name(format!("{prefix}-custom").into()))
            .w(px(22.))
            .h(px(22.))
            .relative()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if let Some(color) = custom_color {
            custom = custom
                .child(outside_ring())
                .child(
                    div()
                        .absolute()
                        .left(px(0.))
                        .top(px(0.))
                        .w(px(22.))
                        .h(px(22.))
                        .rounded_full()
                        .bg(rgb(hex(color))),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(0.))
                        .top(px(0.))
                        .w(px(22.))
                        .h(px(22.))
                        .child(svg().data(ANNOT_COLOR_ARROW_SVG).size(px(22.))),
                );
        } else {
            custom = custom.child(
                div()
                    .absolute()
                    .left(px(0.))
                    .top(px(0.))
                    .w(px(22.))
                    .h(px(22.))
                    .child(svg().data(ANNOT_COLOR_WHEEL_SVG).size(px(22.))),
            );
        }
        row.child(custom)
    }

    /// Anchored editing panel opened by a left click on an existing
    /// annotation. Mirrors macOS `AnnotationSelectSession` + the markup, note
    /// and shape panels it dispatches to.
    fn render_annotation_panel(
        &self,
        window: &mut Window,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let panel = self.annotation_panel.as_ref()?;
        let subtype = panel.snapshot.subtype;
        let is_markup = matches!(
            subtype,
            arc_pdf_engine::AnnotationSubtype::Highlight
                | arc_pdf_engine::AnnotationSubtype::Underline
                | arc_pdf_engine::AnnotationSubtype::Squiggly
                | arc_pdf_engine::AnnotationSubtype::Strikeout
        );
        let is_shape = matches!(
            subtype,
            arc_pdf_engine::AnnotationSubtype::Square
                | arc_pdf_engine::AnnotationSubtype::Circle
                | arc_pdf_engine::AnnotationSubtype::Line
        );
        let is_note = subtype == arc_pdf_engine::AnnotationSubtype::Text;
        if !is_markup && !is_shape && !is_note {
            return None;
        }

        let bounds = self
            .reader
            .read(cx)
            .annotation_bounds_for_snapshot(&panel.snapshot)
            .unwrap_or(panel.bounds);
        let vp = window.viewport_size();
        // macOS `BaseAnchoredPanelController.show`: marginOffset = 7 + 12 when
        // an annotation is selected. Vertical clearance uses toolbar 42 + 10.
        const MARGIN: Pixels = px(19.);
        const BUTTON_W: Pixels = px(32.);
        const BUTTON_H: Pixels = px(40.);
        let (width, height) = if is_note {
            (px(272.), px(268.))
        } else if is_shape {
            (px(248.), px(80.))
        } else {
            // macOS markup edit panel width is driven by the toolbar's
            // intrinsic size: 5×32 + (1 + 8 + 8 divider) + 2×32 + 16 insets ≈ 257.
            (px(257.), px(80.))
        };
        let center_x = bounds.origin.x + bounds.size.width / 2.;
        let left = (center_x - width / 2.)
            .max(MARGIN)
            .min((vp.width - width - MARGIN).max(MARGIN));
        let place_above = bounds.origin.y + bounds.size.height + MARGIN + height
            > vp.height - px(52.);
        let top = if place_above {
            (bounds.origin.y - height - MARGIN).max(MARGIN)
        } else {
            bounds.origin.y + bounds.size.height + MARGIN
        };

        // macOS MaterialBackgroundView: tertiaryColor (#EFEFEF / #323232),
        // cornerRadius 10, NO border, shadow radius 4 / opacity 0.35.
        let bg = if dark {
            rgb(0x32_3232)
        } else {
            rgb(0xEF_EFEF)
        };
        let fg = if dark { rgb(0xFFFFFF) } else { rgb(0x000000) };
        let border = if dark {
            hsla(0.0, 0.0, 1.0, 0.5) // divider tint: white @ 0.5
        } else {
            hsla(0.0, 0.0, 0.0, 0.5) // divider tint: black @ 0.5
        };
        // NotePanelController.configViews paints the panel with the annotation
        // color, independent of light/dark appearance.
        let note_bg = {
            let (r, g, b) = panel.snapshot.color;
            rgb(
                (((r.clamp(0.0, 1.0) * 255.0).round() as u32) << 16)
                    | (((g.clamp(0.0, 1.0) * 255.0).round() as u32) << 8)
                    | ((b.clamp(0.0, 1.0) * 255.0).round() as u32),
            )
        };
        let icon_button = |id: &'static str, data: &'static [u8]| {
            div()
                .id(ElementId::Name(id.into()))
                .w(BUTTON_W)
                .h(BUTTON_H)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .rounded(px(6.))
                .hover(|style| style.bg(hsla(0.0, 0.0, 0.667, 0.2)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(svg().data(data).size(px(20.)).text_color(fg))
        };
        let mut root = div()
            .id("annotation-panel")
            .absolute()
            .left(left)
            .top(top)
            .w(width)
            .h(height)
            .flex()
            .flex_col()
            .pt(px(6.))
            .rounded(px(10.))
            .bg(if is_note { note_bg } else { bg })
            .shadow(vec![BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.35),
                offset: point(px(0.), px(0.)),
                blur_radius: px(10.),
                spread_radius: px(0.),
                inset: false,
            }])
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        if is_markup {
            root = root.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .h(px(40.))
                    .px(px(8.))
                    .gap(px(2.))
                    .child(
                        icon_button("annot-highlight", ANNOT_HIGHLIGHT_SVG).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.apply_markup_subtype(MarkupSubtype::Highlight, cx)
                            }),
                        ),
                    )
                    .child(
                        icon_button("annot-underline", ANNOT_UNDERLINE_SVG).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.apply_markup_subtype(MarkupSubtype::Underline, cx)
                            }),
                        ),
                    )
                    .child(
                        icon_button("annot-squiggly", ANNOT_SQUIGGLY_SVG).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.apply_markup_subtype(MarkupSubtype::Squiggly, cx)
                            }),
                        ),
                    )
                    .child(
                        icon_button("annot-strikeout", ANNOT_STRIKEOUT_SVG).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.apply_markup_subtype(MarkupSubtype::Strikeout, cx)
                            }),
                        ),
                    )
                    .child(
                        icon_button("annot-note", ANNOT_NOTE_SVG).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(panel) = this.annotation_panel.as_mut() {
                                    panel.note_editing = true;
                                }
                                cx.notify();
                            },
                        )),
                    )
                    .child(div().w(px(1.)).h(px(12.)).mx(px(8.)).bg(border))
                    .child(
                        icon_button("annot-lookup", ANNOT_LOOKUP_SVG).on_click(cx.listener(
                            |this, _, _, _cx| {
                                let text = this
                                    .annotation_panel
                                    .as_ref()
                                    .map(|panel| panel.snapshot.contents.clone())
                                    .unwrap_or_default();
                                if !text.is_empty() {
                                    crate::platform::native_lookup(&text);
                                }
                            },
                        )),
                    )
                    .child(
                        icon_button("annot-translate", ANNOT_TRANSLATE_SVG).on_click(cx.listener(
                            |this, _, _, _cx| {
                                let text = this
                                    .annotation_panel
                                    .as_ref()
                                    .map(|panel| panel.snapshot.contents.clone())
                                    .unwrap_or_default();
                                if !text.is_empty() {
                                    crate::platform::native_translate(&text);
                                }
                            },
                        )),
                    ),
            )
            .child(self.annotation_color_row("annot-markup-color", border, cx));
        } else if is_shape {
            root = root
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.))
                        .child(
                            icon_button("annot-border", ANNOT_BORDER_SVG).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.apply_annotation_color((0.0, 0.48, 1.0), cx)
                                }),
                            ),
                        )
                        .child(
                            icon_button("annot-fill", ANNOT_FILL_SVG).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.apply_annotation_fill(Some((1.0, 0.95, 0.55)), cx)
                                },
                            )),
                        )
                        .child(
                            icon_button("annot-thickness", ANNOT_THICKNESS_SVG).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.adjust_annotation_border_width(1.0, cx)
                                }),
                            ),
                        )
                        .child(div().w(px(1.)).h(px(12.)).mx(px(8.)).bg(border))
                        .child(
                            icon_button("annot-shape-note", ANNOT_NOTE_SVG).on_click(cx.listener(
                                |this, _, _, cx| {
                                    if let Some(panel) = this.annotation_panel.as_mut() {
                                        panel.note_editing = true;
                                    }
                                    cx.notify();
                                },
                            )),
                        ),
                )
                .child(self.annotation_color_row("annot-shape-color", border, cx));
        } else {
            let author = if panel.snapshot.title.trim().is_empty() {
                "Admin".to_string()
            } else {
                panel.snapshot.title.clone()
            };
            let mut note_content = div().flex().items_start().gap(px(1.));
            if !panel.note_draft.is_empty() {
                note_content = note_content.child(panel.note_draft.clone());
            }
            if panel.note_editing {
                note_content = note_content.child(
                    div()
                        .w(px(1.5))
                        .h(px(18.))
                        .bg(rgb(0x3B_82F6))
                        .flex_shrink_0(),
                );
            }
            root = root
                .child(self.annotation_color_row_with_ring(
                    "annot-note-color",
                    hsla(0.0, 0.0, 1.0, 1.0),
                    cx,
                ))
                .child(
                    div()
                        .mt(px(6.))
                        .mx(px(16.))
                        .w(px(240.))
                        .h(px(180.))
                        .p(px(10.))
                        .rounded(px(6.))
                        .bg(rgb(0xFF_FFFF))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .h(px(20.))
                                .text_sm()
                                .text_color(rgb(0x1E_1E1E))
                                .child(author),
                        )
                        .child(div().mt(px(2.)).h(px(0.5)).bg(hsla(0.0, 0.0, 0.0, 0.12)))
                        .child(
                            div()
                                .id("annot-note-text")
                                .mt(px(10.))
                                .flex_1()
                                .text_sm()
                                .text_color(rgb(0x1E_1E1E))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(panel) = this.annotation_panel.as_mut() {
                                        panel.note_editing = true;
                                    }
                                    cx.notify();
                                }))
                                .child(note_content),
                        ),
                )
                .child(
                    div()
                        .mt(px(10.))
                        .px(px(16.))
                        .pb(px(8.))
                        .flex()
                        .justify_end()
                        .child(
                            div()
                                .id("annot-delete")
                                .w(px(18.))
                                .h(px(18.))
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.delete_selected_annotation(cx)
                                }))
                                .child(
                                    svg()
                                        .data(ANNOT_DELETE_SVG)
                                        .size(px(18.))
                                        .text_color(rgb(0xFF_FFFF)),
                                ),
                        ),
                );
        }
        Some(root.into_any_element())
    }

    fn link_edit_panel(&self) -> Option<AnyElement> {
        if !self.link_panel_open {
            return None;
        }
        let (page, _) = self.pending_link?;
        Some(
            div()
                .id("pdf-link-edit-panel")
                .absolute()
                .bottom(px(16.))
                .left(px(16.))
                .max_w(px(420.))
                .p(px(10.))
                .bg(hsla(0.0, 0.0, 0.14, 0.96))
                .border_1()
                .border_color(rgb(0x44_888888))
                .rounded(px(6.))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(0x99_cccccc))
                        .child(format!("New link · p.{}", page.0 + 1)),
                )
                .child(
                    div()
                        .mt(px(6.))
                        .max_w(px(380.))
                        .truncate()
                        .text_sm()
                        .child(self.link_url.clone()),
                )
                .child(
                    div()
                        .mt(px(4.))
                        .text_xs()
                        .text_color(rgb(0x99_999999))
                        .child("Type URL · Enter creates the link · Esc cancels"),
                )
                .into_any_element(),
        )
    }

    fn fillsign_draft_panel(&self) -> Option<AnyElement> {
        let draft = self.fillsign_draft.as_ref()?;
        Some(
            div()
                .id("pdf-fillsign-draft-panel")
                .absolute()
                .bottom(px(16.))
                .left(px(16.))
                .max_w(px(420.))
                .p(px(10.))
                .bg(hsla(0.0, 0.0, 0.14, 0.96))
                .border_1()
                .border_color(rgb(0x44_888888))
                .rounded(px(6.))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(0x99_cccccc))
                        .child(format!(
                            "{} · p.{}",
                            draft.tool.label(),
                            draft.page.0 + 1
                        )),
                )
                .child(
                    div()
                        .mt(px(6.))
                        .max_w(px(380.))
                        .truncate()
                        .text_sm()
                        .child(if draft.text.is_empty() {
                            "Type content…".to_string()
                        } else {
                            draft.text.clone()
                        }),
                )
                .child(
                    div()
                        .mt(px(4.))
                        .text_xs()
                        .text_color(rgb(0x99_999999))
                        .child("Type · Enter places · Esc cancels"),
                )
                .into_any_element(),
        )
    }

    fn form_field_panel(&self) -> Option<AnyElement> {
        let field = self.active_form_field.as_ref()?;
        Some(
            div()
                .id("pdf-form-field-panel")
                .absolute()
                .bottom(px(16.))
                .left(px(16.))
                .max_w(px(420.))
                .p(px(10.))
                .bg(hsla(0.0, 0.0, 0.14, 0.96))
                .border_1()
                .border_color(rgb(0x44_3b82f6))
                .rounded(px(6.))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(0x99_cccccc))
                        .child(format!(
                            "Form field · p.{} · {:.0}×{:.0}",
                            field.page.0 + 1,
                            field.rect.size.width,
                            field.rect.size.height
                        )),
                )
                .child(
                    div()
                        .mt(px(6.))
                        .max_w(px(380.))
                        .truncate()
                        .text_sm()
                        .child(if field.value.is_empty() {
                            "Type to fill…".to_string()
                        } else {
                            field.value.clone()
                        }),
                )
                .child(
                    div()
                        .mt(px(4.))
                        .text_xs()
                        .text_color(rgb(0x99_999999))
                        .child("Type fills live · Enter commits · Esc ends"),
                )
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
        for index in 0..page_count {
            let selected = self.page_selection.is_selected(index);
            let thumbnail = navigation.thumbnail_image(index);
            let border_image = thumbnail.clone();
            let col = index % PAGES_COLUMNS;
            let row = index / PAGES_COLUMNS;
            let left = PAGES_INSET_X.as_f32()
                + col as f32 * (item_width.as_f32() + PAGES_GAP.as_f32());
            let top = PAGES_INSET_Y.as_f32()
                + row as f32 * (item_height.as_f32() + PAGES_GAP.as_f32());
            grid = grid.child(
                div()
                    .id(("pages-page", index))
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(item_width)
                    .h(item_height)
                    .flex()
                    .flex_col()
                    .items_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |window, event: &MouseDownEvent, _, cx| {
                            if event.modifiers.platform {
                                window.page_selection.toggle(index);
                            } else if event.modifiers.shift {
                                let anchor = window.page_selection.last_selected().unwrap_or(index);
                                window.page_selection.select_range(anchor, index);
                            } else {
                                window.page_selection.select_single(index);
                            }
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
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
                                    .child(format!("{}", index + 1))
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
                            .child(format!("{}", index + 1)),
                    ),
            );
        }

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
            .bg(if dark { rgb(0x1C1C1E) } else { rgb(0xF7F7F7) })
            .text_color(fg)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
        let mut overlay = div()
            .id("pages-transition-overlay")
            .absolute()
            .inset_0();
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
                                        + (to.size.width.as_f32() - from.size.width.as_f32()) * delta))
                                    .h(px(from.size.height.as_f32()
                                        + (to.size.height.as_f32() - from.size.height.as_f32()) * delta))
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

    fn image_edit_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let key = self.selected_image?;
        let edit = self.image_objects.get(&key)?;
        Some(
            div()
                .id("pdf-image-edit-panel")
                .absolute()
                .bottom(px(16.))
                .left(px(16.))
                .max_w(px(460.))
                .p(px(10.))
                .bg(hsla(0.0, 0.0, 0.14, 0.96))
                .border_1()
                .border_color(rgb(0x44_888888))
                .rounded(px(6.))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(0x99_cccccc))
                        .child(format!(
                            "Image edit · p.{} #{} · {:.0},{:.0} {:.0}x{:.0}",
                            key.0.0 + 1,
                            key.1,
                            edit.rect.origin.x,
                            edit.rect.origin.y,
                            edit.rect.size.width,
                            edit.rect.size.height,
                        )),
                )
                .child(
                    div()
                        .mt(px(6.))
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(
                            Self::panel_button("pdf-image-rotate-left", "Rotate left").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.transform_selected_image(
                                        |matrix| arc_pdf_engine::rotate(matrix, false),
                                        cx,
                                    );
                                }),
                            ),
                        )
                        .child(
                            Self::panel_button("pdf-image-rotate-right", "Rotate right").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.transform_selected_image(
                                        |matrix| arc_pdf_engine::rotate(matrix, true),
                                        cx,
                                    );
                                }),
                            ),
                        )
                        .child(
                            Self::panel_button("pdf-image-flip-h", "Flip H").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.transform_selected_image(
                                        |matrix| arc_pdf_engine::flip(matrix, true),
                                        cx,
                                    );
                                }),
                            ),
                        )
                        .child(
                            Self::panel_button("pdf-image-flip-v", "Flip V").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.transform_selected_image(
                                        |matrix| arc_pdf_engine::flip(matrix, false),
                                        cx,
                                    );
                                }),
                            ),
                        )
                        .child(
                            Self::panel_button("pdf-image-forward", "Forward").on_click(
                                cx.listener(|this, _, _, cx| this.reorder_selected_image(1, cx)),
                            ),
                        )
                        .child(
                            Self::panel_button("pdf-image-backward", "Backward").on_click(
                                cx.listener(|this, _, _, cx| this.reorder_selected_image(-1, cx)),
                            ),
                        )
                        .child(
                            Self::panel_button("pdf-image-delete", "Delete").on_click(
                                cx.listener(|this, _, _, cx| this.remove_selected_image(cx)),
                            ),
                        ),
                )
                .into_any_element(),
        )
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
                crate::tooltip::tip(toolbar_icon_button("pdf-sidebar-collapse", PDF_SIDEBAR_SVG, dark, icon_color), crate::tooltip::tip_label("Hide sidebar", Some("⌘ + ⌥ + B")))
                    .no_drag()
                    .on_click(cx.listener(Self::toggle_sidebar)),
            )
            .child(
                crate::tooltip::tip(toolbar_icon_button("pdf-ai", PDF_AI_SVG, dark, icon_color), crate::tooltip::tip_label("Toggle AI Chat", None))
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
        let border = if dark { rgb(0x3B3B3D) } else { rgb(0xD6D6D8) };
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
                    crate::tooltip::tip(toolbar_icon_button("pdf-sidebar-toggle", PDF_SIDEBAR_SVG, dark, icon_color), crate::tooltip::tip_label("Toggle Navigator", Some("⌘ + ⌥ + B")))
                        .no_drag()
                        .on_click(cx.listener(Self::toggle_sidebar)),
                )
                .child(
                    crate::tooltip::tip(toolbar_icon_button("pdf-ai", PDF_AI_SVG, dark, icon_color), crate::tooltip::tip_label("Toggle AI Chat", None))
                        .no_drag()
                        .on_click(cx.listener(Self::toggle_ai_panel)),
                )
            })
            .child(
                crate::tooltip::tip(toolbar_icon_button("pdf-home", PDF_HOME_SVG, dark, icon_color), crate::tooltip::tip_label("Show Library", None))
                    .no_drag()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_tools_popover(cx);
                        // Home opens the library above this PDF window; the
                        // PDF stays open underneath.
                        cx.spawn(async move |_, cx| {
                            cx.update(|app| crate::open_library_window(app));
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
                            div()
                                .absolute()
                                .top(px(32.))
                                .left(px(0.))
                                .w(px(190.))
                                .flex()
                                .flex_col()
                                .p(px(4.))
                                .rounded(px(6.))
                                .bg(if dark { rgb(0x2C2C2E) } else { rgb(0xFFFFFF) })
                                .border_1()
                                .border_color(border)
                                .shadow(small_shadow())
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
                crate::tooltip::tip(toolbar_icon_button("pdf-share", PDF_SHARE_SVG, dark, icon_color), crate::tooltip::tip_label("Share", None))
                    .no_drag()
                    .opacity(0.5),
            )
    }


    /// Work-mode button group, centred on the PDF viewport regardless of the
    /// sidebar state. Positioned absolutely by `render_chrome`.
    fn render_workmode_group(
        &self,
        dark: bool,
        border: Rgba,
        muted: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let icon_color: Hsla = if dark { rgb(0xE7E7E7).into() } else { rgb(0x1D1D1F).into() };
        let work_mode = self.reader.read(cx).work_mode();
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                crate::tooltip::tip(toolbar_toggle_button(
                    "pdf-markup",
                    PDF_MARKUP_SVG,
                    dark,
                    icon_color,
                    work_mode == WorkMode::Markup,
                ), crate::tooltip::tip_label("Comment", None))
                .no_drag()
                .on_click(cx.listener(Self::set_markup_tool)),
            )
            .child(
                crate::tooltip::tip(toolbar_toggle_button(
                    "pdf-edit",
                    PDF_EDIT_SVG,
                    dark,
                    icon_color,
                    work_mode == WorkMode::Edit,
                ), crate::tooltip::tip_label("Edit PDF content", None))
                .no_drag()
                .on_click(cx.listener(Self::set_edit_tool)),
            )
            .child(
                crate::tooltip::tip(toolbar_toggle_button(
                    "pdf-fillsign",
                    PDF_FILLSIGN_SVG,
                    dark,
                    icon_color,
                    work_mode == WorkMode::FillSign,
                ), crate::tooltip::tip_label("Fill & Sign", None))
                .no_drag()
                .on_click(cx.listener(Self::set_fillsign_tool)),
            )
            .child(
                crate::tooltip::tip(toolbar_toggle_button(
                    "pdf-pages",
                    PDF_PAGES_SVG,
                    dark,
                    icon_color,
                    self.pages_view_active,
                ), crate::tooltip::tip_label("Show All Pages", None))
                .no_drag()
                .on_click(cx.listener(Self::set_pages_view)),
            )
            .child(
                div()
                    .relative()
                    .child(
                        crate::tooltip::tip(toolbar_toggle_button(
                            "pdf-tools",
                            PDF_TOOLS_SVG,
                            dark,
                            icon_color,
                            self.tools_popover_open,
                        ), crate::tooltip::tip_label("tools", None))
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
                        .child(self.render_tools_popover(dark, border, muted, cx))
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
        // top chrome so the PDF canvas and toolbar read as one surface.
        let content_bg = if dark { rgb(0x1C1C1C) } else { rgb(0xFFFFFF) };
        let border: Rgba = if dark { rgb(0x3B3B3D) } else { rgb(0xD6D6D8) };
        let muted: Hsla = if dark {
            rgb(0x98989D).into()
        } else {
            rgb(0x6E6E73).into()
        };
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
                    .left(sidebar_width)
                    .w(center_width)
                    .bg(content_bg),
            )
            .when(self.sidebar_width > px(0.), |d| d.child(self.render_sidebar_header(dark, cx)))
            .child(self.render_toolbar(dark, cx))
            // Work-mode buttons are centred on the PDF viewport, not the
            // toolbar: stable whether the sidebar is open or closed.
            .child(
                div()
                    .absolute()
                    .left(center_x - px(91.))
                    .top(px(11.))
                    .child(self.render_workmode_group(dark, border, muted, cx)),
            )
    }
}

impl Focusable for PdfWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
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
                    let Ok(Ok(dirty)) = actor.is_dirty().await else { return; };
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
        let glass_dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        self.sidebar_glass.sync(
            if self.sidebar_open {
                f32::from(sidebar_width)
            } else {
                0.
            },
            window,
            glass_dark,
        );
        let inspector_width = self.inspector_visible_width;
        self.inspector_glass
            .sync(f32::from(inspector_width), window, glass_dark);
        self.navigation.update(cx, |nav, _| nav.set_sidebar_width(sidebar_width));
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
            matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark),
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

        // Register the text-input (IME) handler while a text session is active.
        // Painted first (behind the reader) so it never intercepts clicks; its
        // bounds are the coordinate space the platform uses for candidates.
        let input_layer = self.text_session.is_some().then(|| {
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
        let workspace_bg: Hsla = if crate::platform::NativeSidebarGlass::supported() {
            hsla(0., 0., 0., 0.)
        } else if dark {
            rgb(0x1C1C1E).into()
        } else {
            rgb(0xF7F7F7).into()
        };
        div()
            .id("pdf-workspace")
            .key_context("pdf")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .bg(workspace_bg)
            .on_key_down(cx.listener(Self::on_save_key))
            .on_action(cx.listener(|this, _: &Save, window, cx| this.save(window, cx)))
            .capture_action(cx.listener(|this, _: &Undo, _, cx| {
                this.undo(cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &Redo, _, cx| {
                this.redo(cx);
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
            .flex()
            .flex_col()
            .child(self.render_chrome(dark, sidebar_width, center_width, cx))
            .child(
                div()
                    .id("pdf-workspace")
                    .relative()
                    .flex_1()
                    .flex()
                    .flex_row()
                    .child(left)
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
                            .when(
                                self.reader.read(cx).work_mode() == WorkMode::Edit,
                                |d| d.child(self.edit_toolbar.clone()),
                            )
                            .when(
                                self.reader.read(cx).work_mode() == WorkMode::FillSign,
                                |d| d.child(self.fillsign_toolbar.clone()),
                            )
                            // Text editing is now driven by the right-side
                            // TextFormatPanel; the old floating debug overlay
                            // (text_edit_panel) is intentionally not mounted.
                            .children(self.link_edit_panel())
                            .children(self.fillsign_draft_panel())
                            .children(self.form_field_panel())
                            .children(self.image_edit_panel(cx))
                            .child(self.markup_panel.clone())
                            .when(self.annotation_panel.is_some(), |d| {
                                d.child(deferred(
                                    div()
                                        .id("pdf-annotation-dismiss")
                                        .absolute()
                                        .top(px(0.))
                                        .left(px(0.))
                                        .size(px(0.))
                                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                            this.close_annotation_panel(cx)
                                        })),
                                ))
                            })
                            .children(self.render_annotation_panel(window, dark, cx)),
                    )
                    .child(right)
                    .children(self.pages_panel(dark, cx))
                    .children(self.pages_transition_overlay())
                    .children(self.overlay(window, cx))
                    .children(scrollbar_el),
            )
            .child(if self.sidebar_open && drag != Some(PaneDrag::Inspector) {
                self.resize_strip(PaneDrag::Sidebar, dark, cx).into_any_element()
            } else {
                div().into_any_element()
            })
            .child(if self.inspector_open && drag != Some(PaneDrag::Sidebar) {
                self.resize_strip(PaneDrag::Inspector, dark, cx).into_any_element()
            } else {
                div().into_any_element()
            })
            .when_some(marked_capsule, |d, layer| d.child(layer))
            .when(
                self.context_menu.is_some(),
                |d| {
                    d.child(deferred(
                        div()
                            .id("pdf-context-dismiss")
                            .absolute()
                            .top(px(0.))
                            .left(px(0.))
                            .size(px(0.))
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                this.close_context_menu(cx)
                            })),
                    ))
                },
            )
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
                    canvas(|_, _, _| {}, |_, _, window, _| window.request_animation_frame())
                        .absolute()
                        .size_0(),
                )
            })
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
    let x1 = (content.origin.x + content.size.width + expand)
        .min(bounds.origin.x + bounds.size.width);
    let y1 = (content.origin.y + content.size.height + expand)
        .min(bounds.origin.y + bounds.size.height);

    let border = px(3.);
    let half = px(border.as_f32() * 0.5);
    let x0 = x0 + half;
    let y0 = y0 + half;
    let x1 = x1 - half;
    let y1 = y1 - half;
    let radius = px(
        4.0f32
            .min((x1 - x0).as_f32() * 0.5)
            .min((y1 - y0).as_f32() * 0.5),
    );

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

fn tool_for_kind(kind: ToolKind) -> Option<arc_pdf_core::FillSignTool> {
    match kind {
        ToolKind::FillText => Some(arc_pdf_core::FillSignTool::Text),
        ToolKind::FillSignature => Some(arc_pdf_core::FillSignTool::Signature),
        ToolKind::FillDate => Some(arc_pdf_core::FillSignTool::Date),
        ToolKind::FillCheck => Some(arc_pdf_core::FillSignTool::Check),
        ToolKind::FillCross => Some(arc_pdf_core::FillSignTool::Cross),
        ToolKind::FillStamp => Some(arc_pdf_core::FillSignTool::Stamp),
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

fn text_utf16_len(character: &arc_pdf_core::CharacterInfo) -> usize {
    if character.is_hard_line_break {
        1
    } else if character.is_soft_line_break {
        0
    } else {
        character.semantic_text.encode_utf16().count()
    }
}

/// Concatenate the editable text as the IME sees it (hard breaks as `\n`).
fn document_text(model: &arc_pdf_core::TextModel) -> String {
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

fn utf16_offset_for_char(model: &arc_pdf_core::TextModel, char_index: usize) -> usize {
    model
        .characters
        .iter()
        .take(char_index)
        .map(text_utf16_len)
        .sum()
}

fn char_index_for_utf16(model: &arc_pdf_core::TextModel, offset: usize) -> usize {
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
        let model = self.text_session.as_ref()?.current();
        let start = utf16_offset_for_char(model, self.text_caret);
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
        self.text_session.is_some()
    }
}
