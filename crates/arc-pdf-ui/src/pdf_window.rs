//! GPUI window for viewing a PDF document.
//!
//! First migration slice: the three-pane workspace shell. Sidebar and
//! inspector are structural placeholders; the center pane hosts the reader.

mod history;

use arc_pdf_core::{MarkupStyle, MarkupSubtype};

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
const PDF_SIDEBAR_WIDTH: Pixels = px(250.);
const PDF_INSPECTOR_WIDTH: Pixels = px(250.);
const PDF_CENTER_MIN: Pixels = px(400.);
use crate::markup_toolbar::{
    MarkupStampSelected, MarkupTool, MarkupToolSelected, MarkupToolbar,
};
use crate::text_markup_panel::{MarkupRequested, TextMarkupPanel};
use arc_pdf_view::{
    AnnotationEdited, AnnotationSelected, NavigationPanelState, PdfView, SelectionChanged,
    SelectionCommitted, ToolKind, WorkMode,
};
use arc_pdf_runtime::PdfiumActor;
use gpui::prelude::*;
use gpui::*;
use std::path::PathBuf;

// Global actions for the PDF window. Registered by the root app so Save and
// tool changes work anywhere in the window, matching Swift's command menu.
actions!(
    pdf,
    [
        Save,
        ReadTool,
        WatermarkTool,
        TextTool,
        CancelTool,
        Undo,
        Redo,
        MarkupHighlight,
        MarkupUnderline,
        MarkupStrikeout,
        MarkupNote,
    ]
);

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

pub struct PdfWindow {
    path: PathBuf,
    sidebar_open: bool,
    inspector_open: bool,
    sidebar_width: Pixels,
    inspector_width: Pixels,
    sidebar_drag: Option<PaneDrag>,
    actor: PdfiumActor,
    reader: Entity<PdfView>,
    navigation: Entity<NavigationPanelState>,
    focus: FocusHandle,
    save_status: SaveStatus,
    title_menu_open: bool,
    selected_annotation: Option<arc_pdf_view::AnnotationSelection>,
    /// Active text-edit session, created from an async `TextModel` snapshot.
    text_session: Option<arc_pdf_view::TextEditSession>,
    /// Session id registered with the actor when the text session began.
    text_session_id: Option<u64>,
    /// Anchored panel shown after a text selection gesture completes.
    markup_panel: Entity<TextMarkupPanel>,
    /// Markup work-mode toolbar; only visible in `WorkMode::Markup`.
    markup_toolbar: Entity<MarkupToolbar>,
    /// Swift `ReadToolController.markupMode`: when set, a completed text
    /// selection creates a markup directly instead of showing the panel.
    markup_style: Option<MarkupStyle>,
    /// Mirrors Swift's per-document UndoManager canUndo/canRedo menu state.
    pub(crate) can_undo: bool,
    pub(crate) can_redo: bool,
}

impl PdfWindow {
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let actor = PdfiumActor::spawn(cx, cx.background_executor());
        let navigation = cx.new(|cx| NavigationPanelState::new(actor.clone(), cx));
        let reader = cx.new(|cx| PdfView::new(actor.clone(), cx));
        cx.subscribe(&reader, |this, _, event: &AnnotationSelected, cx| {
            this.selected_annotation = Some(event.0);
            cx.notify();
        })
        .detach();
        cx.subscribe(&reader, |this, _, _: &AnnotationEdited, cx| {
            this.refresh_history_status(cx);
        })
        .detach();
        let markup_panel = cx.new(|_| TextMarkupPanel::new());
        let markup_toolbar = cx.new(|_| MarkupToolbar::new());
        cx.subscribe(&reader, |this, _, event: &SelectionChanged, cx| {
            // `SelectionChanged` also fires during a drag. Only update the
            // floating panel here; markup creation waits for `SelectionCommitted`.
            this.markup_panel.update(cx, |panel, cx| {
                panel.update_selection(event.selection.clone(), event.bounds, cx);
            });
        })
        .detach();
        cx.subscribe(&reader, |this, _, event: &SelectionCommitted, cx| {
            // Swift `showSelectionPanelIfNeeded`: markupMode present means
            // create the annotation directly, no floating panel.
            let Some(style) = this.markup_style else {
                return;
            };
            this.reader.update(cx, |reader, cx| {
                reader.create_markup(&event.selection, style, cx)
            });
            this.refresh_history_status(cx);
            this.reader.update(cx, |reader, cx| reader.clear_selection(cx));
        })
        .detach();
        cx.subscribe(&markup_toolbar, |this, _, event: &MarkupToolSelected, cx| {
            this.on_markup_tool_selected(event.0, cx);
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
            sidebar_open: false,
            inspector_open: false,
            sidebar_width: PDF_SIDEBAR_WIDTH,
            inspector_width: PDF_INSPECTOR_WIDTH,
            sidebar_drag: None,
            actor,
            reader,
            navigation,
            focus: cx.focus_handle(),
            save_status: SaveStatus::Idle,
            title_menu_open: false,
            selected_annotation: None,
            text_session: None,
            text_session_id: None,
            markup_panel,
            markup_toolbar,
            markup_style: None,
            can_undo: false,
            can_redo: false,
        }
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
        self.reader
            .update(cx, |reader, cx| reader.commit_pending_annotations(cx));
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
            }
        })
        .detach();
    }


    fn on_save_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.text_session.is_some() && event.keystroke.key.as_str() == "enter" {
            self.commit_text_edit(window, cx);
            return;
        }
        if self.text_session.is_some()
            && event.keystroke.key_char.is_some()
            && !event.keystroke.modifiers.modified()
        {
            if let Some(ch) = event.keystroke.key_char.as_ref().and_then(|s| s.chars().next()) {
                self.type_text(ch, cx);
            }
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
    pub fn begin_text_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.text_session.is_some() || self.text_session_id.is_some() {
            return;
        }
        let page = self.reader.read(cx).current_page();
        let actor = self.actor.clone();
        let this = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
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
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Type one character into the active text session. This minimal input
    /// surface replaces the whole semantic string; the full caret/selection
    /// edit view is a later slice. Character codes are derived from the
    /// original model's first glyph so raw PDF encoding is preserved.
    pub fn type_text(&mut self, ch: char, cx: &mut Context<Self>) {
        let Some(session) = self.text_session.as_mut() else {
            return;
        };
        let mut next = session.current().clone();
        if next.characters.is_empty() {
            return;
        }
        next.characters[0].char_code = ch as u32;
        next.characters[0].semantic_text = ch.to_string();
        if session.set_current(next) {
            cx.notify();
        }
    }

    /// Commit the active text edit through the existing four-phase/save
    /// path. The session's dynamic `isEmpty` prevents no-op commits.
    pub fn commit_text_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.text_session.take() else {
            return;
        };
        if session.is_empty() {
            self.text_session_id = None;
            return;
        }
        let Some(id) = self.text_session_id.take() else {
            return;
        };
        let command = session.command();
        let actor = self.actor.clone();
        let reader = self.reader.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let committed = actor.commit_session(id, command).await;
            if let (Ok(Ok(snapshot)), Some(reader)) = (actor.edit_snapshot().await, reader.upgrade()) {
                cx.update_entity(&reader, |view, cx| {
                    view.set_content_generation(snapshot.content_generation, cx);
                });
            }
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    if matches!(committed, Ok(Ok(true))) {
                        window.save_status = SaveStatus::Idle;
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Switch the active tool through the Swift tool-switch order: compute
    /// the receipt on the view, commit any active session on the actor, then
    /// activate the new tool and refresh the generation snapshot.
    fn switch_tool(&mut self, mode: WorkMode, tool: ToolKind, cx: &mut Context<Self>) {
        let reader = self.reader.clone();
        // Swift `switchToTool` calls `commitAllActiveSessions()` first: pen
        // strokes stay as draft layers until this boundary.
        reader.update(cx, |reader, cx| reader.commit_pending_annotations(cx));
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
        self.switch_tool(WorkMode::Read, ToolKind::Read, cx);
    }

    fn set_watermark_tool(
        &mut self,
        _: &ClickEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.switch_tool(WorkMode::Edit, ToolKind::Watermark, cx);
    }

    fn set_markup_tool(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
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
            self.switch_tool(WorkMode::Markup, ToolKind::TextSelect, cx);
            return;
        }
        self.markup_style = None;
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

    fn set_fillsign_tool(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.switch_tool(WorkMode::FillSign, ToolKind::Read, cx);
    }

    fn toggle_title_menu(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.title_menu_open = !self.title_menu_open;
        cx.notify();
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

    fn toggle_sidebar(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        cx.notify();
    }

    fn pane(&self, drag: PaneDrag, label: &str, width: Pixels, open: bool) -> impl IntoElement {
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
            .border_r_1()
            .border_color(rgb(0x33_333333))
            .bg(if drag == PaneDrag::Inspector {
                hsla(0.0, 0.0, 0.11, 0.96)
            } else {
                hsla(0.0, 0.0, 0.13, 0.96)
            })
            .child(
                div()
                    .p(px(12.))
                    .text_sm()
                    .text_color(rgb(0x99_999999))
                    .child(detail),
            );
        if open {
            pane.into_any_element()
        } else {
            div().w(px(0.)).h_full().into_any_element()
        }
    }

    fn resize_strip(&self, drag: PaneDrag, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id(drag.id())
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
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _window, cx| {
                    this.sidebar_drag = Some(drag);
                    cx.notify();
                }),
            )
    }

    /// Minimal text-edit surface. The full caret/selection editor is a later
    /// slice; this panel shows the semantic string and the pending state.
    fn text_edit_panel(&self, _cx: &mut Context<Self>) -> Option<AnyElement> {
        let session = self.text_session.as_ref()?;
        Some(
            div()
                .id("pdf-text-edit-panel")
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
                            "Text edit · p.{} · {}",
                            session.page().0 + 1,
                            if session.is_empty() { "clean" } else { "modified" }
                        )),
                )
                .child(
                    div()
                        .mt(px(6.))
                        .text_sm()
                        .child(session.current().semantic_string()),
                )
                .child(
                    div()
                        .mt(px(4.))
                        .text_xs()
                        .text_color(rgb(0x99_999999))
                        .child("Type to replace the first glyph · Enter commits · Esc cancels"),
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
                        PaneDrag::Sidebar => this.sidebar_width = width,
                        PaneDrag::Inspector => this.inspector_width = width,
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
            .child(div().flex_1().title_bar())
            .child(
                toolbar_icon_button("pdf-sidebar-collapse", PDF_SIDEBAR_SVG, dark, icon_color)
                    .no_drag()
                    .on_click(cx.listener(Self::toggle_sidebar)),
            )
            .child(
                toolbar_icon_button("pdf-ai", PDF_AI_SVG, dark, icon_color)
                    .no_drag()
                    .opacity(0.5),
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
        let work_mode = self.reader.read(cx).work_mode();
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
                        .no_drag()
                        .on_click(cx.listener(Self::toggle_sidebar)),
                )
                .child(
                    toolbar_icon_button("pdf-ai", PDF_AI_SVG, dark, icon_color)
                        .no_drag()
                        .opacity(0.5),
                )
                .child(div().w(px(1.)).h(px(20.)).mx(px(2.)).bg(border))
            })
            .child(
                toolbar_icon_button("pdf-home", PDF_HOME_SVG, dark, icon_color)
                    .no_drag()
                    .on_click(cx.listener(|_, _, _, cx| {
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
            .child(div().flex_1().min_w_0().title_bar())
            .child(
                toolbar_toggle_button(
                    "pdf-markup",
                    PDF_MARKUP_SVG,
                    dark,
                    icon_color,
                    work_mode == WorkMode::Markup,
                )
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
                .no_drag()
                .on_click(cx.listener(Self::set_watermark_tool)),
            )
            .child(
                toolbar_toggle_button(
                    "pdf-fillsign",
                    PDF_FILLSIGN_SVG,
                    dark,
                    icon_color,
                    work_mode == WorkMode::FillSign,
                )
                .no_drag()
                .on_click(cx.listener(Self::set_fillsign_tool)),
            )
            .child(
                toolbar_icon_button("pdf-pages", PDF_PAGES_SVG, dark, icon_color)
                    .no_drag()
                    .opacity(0.5),
            )
            .child(
                toolbar_icon_button("pdf-tools", PDF_TOOLS_SVG, dark, icon_color)
                    .no_drag()
                    .opacity(0.5),
            )
            .child(div().flex_1().min_w_0().title_bar())
            .child(
                toolbar_icon_button("pdf-share", PDF_SHARE_SVG, dark, icon_color)
                    .no_drag()
                    .opacity(0.5),
            )
    }

    /// Full-width titlebar row. The thin line at the sidebar's right edge is
    /// the GPUI equivalent of `NSTrackingSeparatorToolbarItem` (divider 0).
    fn render_chrome(&self, dark: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let border = if dark { rgb(0x3B3B3D) } else { rgb(0xD6D6D8) };
        div()
            .h(TOOLBAR_HEIGHT)
            .flex_none()
            .relative()
            .flex()
            .flex_row()
            .when(self.sidebar_open, |d| d.child(self.render_sidebar_header(dark, cx)))
            .child(self.render_toolbar(dark, cx))
            .when(self.sidebar_open, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(0.))
                        .bottom(px(0.))
                        .left(self.sidebar_width - px(1.))
                        .w(px(1.))
                        .bg(border),
                )
            })
    }
}

impl Focusable for PdfWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PdfWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sidebar_width = self.sidebar_width;
        self.navigation.update(cx, |nav, _| nav.set_sidebar_width(sidebar_width));
        let drag = self.sidebar_drag;
        let left = if self.sidebar_open {
            div()
                .h_full()
                .w(self.sidebar_width)
                .flex_shrink_0()
                .border_r_1()
                .border_color(rgb(0x33_333333))
                .child(self.navigation.clone())
                .into_any_element()
        } else {
            div().w(px(0.)).h_full().into_any_element()
        };
        let right = self.pane(
            PaneDrag::Inspector,
            "Inspector",
            self.inspector_width,
            self.inspector_open,
        );
        let reader = self.reader.clone();
        let center_width = window.viewport_size().width
            - if self.sidebar_open { self.sidebar_width } else { px(0.) }
            - if self.inspector_open {
                self.inspector_width
            } else {
                px(0.)
            };
        self.markup_toolbar
            .update(cx, |toolbar, _| toolbar.set_available_width(center_width));
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );

        div()
            .id("pdf-workspace")
            .key_context("pdf")
            .track_focus(&self.focus)
            .size_full()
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
            .on_action(cx.listener(|this, _: &WatermarkTool, window, cx| {
                this.set_watermark_tool(&ClickEvent::default(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &TextTool, window, cx| {
                this.begin_text_edit(window, cx);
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
            .child(self.render_chrome(dark, cx))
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
                            .child(reader)
                            // MarkupToolbar is an overlay on the PDF area,
                            // matching UnifiedOverlayController: it must not
                            // take part in flex layout or shrink the reader.
                            .when(
                                self.reader.read(cx).work_mode() == WorkMode::Markup,
                                |d| d.child(self.markup_toolbar.clone()),
                            )
                            .children(self.text_edit_panel(cx))
                            .child(self.markup_panel.clone()),
                    )
                    .child(right)
                    .child(if self.sidebar_open && drag != Some(PaneDrag::Inspector) {
                        self.resize_strip(PaneDrag::Sidebar, cx).into_any_element()
                    } else {
                        div().into_any_element()
                    })
                    .child(if self.inspector_open && drag != Some(PaneDrag::Sidebar) {
                        self.resize_strip(PaneDrag::Inspector, cx).into_any_element()
                    } else {
                        div().into_any_element()
                    })
                    .children(self.overlay(window, cx)),
            )
    }
}
