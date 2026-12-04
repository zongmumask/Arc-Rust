//! GPUI window for viewing a PDF document.
//!
//! First migration slice: the three-pane workspace shell. Sidebar and
//! inspector are structural placeholders; the center pane hosts the reader.

use crate::i18n::tr;
use crate::style::{
    toolbar_label_button, PDF_HOME_SVG, PDF_INSPECTOR_SVG, PDF_READ_SVG, PDF_SAVE_SVG,
    PDF_SIDEBAR_SVG, PDF_TEXT_SVG, PDF_WATERMARK_SVG,
};

// Mirrors PDFWorkspaceSplitViewController split items (Swift baseline).
const PDF_SIDEBAR_MIN: Pixels = px(250.);
const PDF_SIDEBAR_MAX: Pixels = px(400.);
const PDF_INSPECTOR_MIN: Pixels = px(250.);
const PDF_INSPECTOR_MAX: Pixels = px(400.);
const PDF_PANE_WIDTH: Pixels = px(250.);
const PDF_CENTER_MIN: Pixels = px(400.);
use arc_pdf_view::{
    AnnotationSelected, NavigationPanelController, PdfView, ToolKind, WorkMode,
};
use arc_pdf_viewer::PdfiumActor;
use gpui::prelude::*;
use gpui::*;
use std::path::PathBuf;

// Global actions for the PDF window. Registered by the root app so Save and
// tool changes work anywhere in the window, matching Swift's command menu.
actions!(pdf, [Save, ReadTool, WatermarkTool, TextTool, CancelTool]);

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
    navigation: Entity<NavigationPanelController>,
    focus: FocusHandle,
    save_status: SaveStatus,
    selected_annotation: Option<arc_pdf_view::AnnotationSelection>,
    /// Active text-edit session, created from an async `TextModel` snapshot.
    text_session: Option<arc_pdf_view::TextEditSession>,
    /// Session id registered with the actor when the text session began.
    text_session_id: Option<u64>,
}

impl PdfWindow {
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let actor = PdfiumActor::spawn(cx, cx.background_executor());
        let navigation = cx.new(|cx| NavigationPanelController::new(actor.clone(), cx));
        let reader = cx.new(|cx| PdfView::new(actor.clone(), cx));
        cx.subscribe(&reader, |this, _, event: &AnnotationSelected, cx| {
            this.selected_annotation = Some(event.0);
            cx.notify();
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
            sidebar_width: PDF_PANE_WIDTH,
            inspector_width: PDF_PANE_WIDTH,
            sidebar_drag: None,
            actor,
            reader,
            navigation,
            focus: cx.focus_handle(),
            save_status: SaveStatus::Idle,
            selected_annotation: None,
            text_session: None,
            text_session_id: None,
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
    pub fn cancel_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        self.switch_tool(WorkMode::Read, ToolKind::Read, window, cx);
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
                .begin_session(arc_pdf_viewer::EditCommand::EditText(Box::new(
                    arc_pdf_viewer::TextEdit {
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
    fn switch_tool(
        &mut self,
        mode: WorkMode,
        tool: ToolKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reader = self.reader.clone();
        let (receipt, sessions) =
            reader.update(cx, |reader, _| reader.switch_tool(mode, tool));
        let _ = receipt; // alignment/panel/selection are UI-only in this slice.
        let actor = self.actor.clone();
        let reader_weak = reader.downgrade();
        cx.spawn_in(window, async move |this, cx| {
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

    fn set_read_tool(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.switch_tool(WorkMode::Read, ToolKind::Read, window, cx);
    }

    fn set_watermark_tool(
        &mut self,
        _: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.switch_tool(WorkMode::Edit, ToolKind::Watermark, window, cx);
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

    fn toggle_inspector(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.inspector_open = !self.inspector_open;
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
}

impl Focusable for PdfWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PdfWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let path = self.path.clone();
        let reader = self.reader.clone();
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let icon_color: Hsla = if dark {
            rgb(0xE7E7E7).into()
        } else {
            rgb(0x1D1D1F).into()
        };

        div()
            .key_context("pdf")
            .size_full()
            .on_key_down(cx.listener(Self::on_save_key))
            .on_action(cx.listener(|this, _: &Save, window, cx| this.save(window, cx)))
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
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(44.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .border_b_1()
                    .border_color(rgb(0x33_333333))
                    .child(
                        toolbar_label_button(
                            "pdf-sidebar-toggle",
                            PDF_SIDEBAR_SVG,
                            tr("Sidebar").as_ref(),
                            dark,
                            icon_color,
                        )
                        .on_click(cx.listener(Self::toggle_sidebar)),
                    )
                    .child(
                        toolbar_label_button(
                            "pdf-home",
                            PDF_HOME_SVG,
                            tr("Home").as_ref(),
                            dark,
                            icon_color,
                        )
                        .on_click(cx.listener(|_, _, window, _| {
                            window.remove_window();
                        })),
                    )
                    .child(
                        toolbar_label_button(
                            "pdf-save",
                            PDF_SAVE_SVG,
                            tr("Save").as_ref(),
                            dark,
                            icon_color,
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.save(window, cx);
                        })),
                    )
                    .child(
                        toolbar_label_button(
                            "pdf-tool-read",
                            PDF_READ_SVG,
                            tr("Read").as_ref(),
                            dark,
                            icon_color,
                        )
                        .on_click(cx.listener(Self::set_read_tool)),
                    )
                    .child(
                        toolbar_label_button(
                            "pdf-tool-watermark",
                            PDF_WATERMARK_SVG,
                            tr("Watermark").as_ref(),
                            dark,
                            icon_color,
                        )
                        .on_click(cx.listener(Self::set_watermark_tool)),
                    )
                    .child(
                        toolbar_label_button(
                            "pdf-tool-text",
                            PDF_TEXT_SVG,
                            tr("Text").as_ref(),
                            dark,
                            icon_color,
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.begin_text_edit(window, cx);
                        })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(0x99_999999))
                            .child(self.reader.read(cx).work_mode().label().to_string()),
                    )
                    .child(
                        toolbar_label_button(
                            "pdf-inspector-toggle",
                            PDF_INSPECTOR_SVG,
                            tr("Inspector").as_ref(),
                            dark,
                            icon_color,
                        )
                        .on_click(cx.listener(Self::toggle_inspector)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(path.display().to_string()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(0x99_999999))
                            .child(match &self.save_status {
                                SaveStatus::Idle => String::new(),
                                SaveStatus::Saving => "Saving…".to_string(),
                                SaveStatus::Saved(count) => format!("Saved ({count} sessions)"),
                                SaveStatus::Failed(error) => format!("Save failed: {error}"),
                            }),
                    ),
            )
            .child(
                div()
                    .id("pdf-workspace")
                    .relative()
                    .flex_1()
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    .child(left)
                    .child(
                        div()
                            .id("pdf-center")
                            .flex_1()
                            .h_full()
                            .min_w(PDF_CENTER_MIN)
                            .child(reader)
                            .children(self.text_edit_panel(cx)),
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
