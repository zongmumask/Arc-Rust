//! egui migration of the old GPUI AI chat panel (`crates/shell/src/ai_panel.rs`).
//! Keeps the same seven layout bands, suggested actions, streaming bubbles,
//! read-only tool loop, per-document history and model/language popovers.

use arc_pdf_ai::{
    history::{ChatHistoryStore, HistoryManager},
    models::{
        self, AIProviderType, AIResponse, AIResponseType, AIMessage, AIMessageRole, Language,
        PDFContext,
    },
    provider::{self, ProviderConfig},
    prompt, service,
    tools::{self, ToolContext},
    AIError,
};
use egui::{Color32, Context, FontId, Pos2, Rect, Sense, TextEdit, Ui, Vec2};
use std::sync::{mpsc, Arc, RwLock};

use crate::ai_settings;
use crate::scrollbar::ArcScrollArea;
use crate::theme::ACCENT;

const SUGGESTED_ACTIONS: [(&str, &str); 6] = [
    ("summarize", "Summarize"),
    ("translate", "Translate"),
    ("extract_table", "Table"),
    ("diagram", "Diagram"),
    ("outline", "Outline"),
    ("questions", "Questions"),
];

/// Snapshot host built from the active document tab, matching old
/// `AiHostSnapshot`. Page text is prefetched from the PDF actor.
#[derive(Clone)]
pub struct AiHostSnapshot {
    pub title: String,
    pub page_count: usize,
    pub current_page: usize,
    pub selected_text: Option<String>,
    pub page_texts: Arc<RwLock<Vec<String>>>,
    pub annotations: String,
    pub bookmarks: String,
}

impl AiHostSnapshot {
    fn page_text(&self, page: usize, max_chars: usize) -> Result<String, String> {
        let texts = self.page_texts.read().map_err(|e| e.to_string())?;
        let text = texts
            .get(page.saturating_sub(1))
            .cloned()
            .unwrap_or_default();
        if text.len() > max_chars {
            Ok(format!("{}…[truncated]", &text[..max_chars]))
        } else {
            Ok(text)
        }
    }

    fn search(&self, query: &str) -> Result<String, String> {
        let texts = self.page_texts.read().map_err(|e| e.to_string())?;
        let lower = query.to_lowercase();
        let mut out = Vec::new();
        for (index, text) in texts.iter().enumerate() {
            if let Some(pos) = text.to_lowercase().find(&lower) {
                let start = pos.saturating_sub(40);
                let end = (pos + query.len() + 40).min(text.len());
                out.push(format!("Page {}: …{}…", index + 1, &text[start..end]));
                if out.len() >= 10 {
                    break;
                }
            }
        }
        Ok(if out.is_empty() {
            "No matches found.".into()
        } else {
            out.join("\n")
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum PopupMenu {
    Model,
    Language,
}

#[derive(Clone)]
struct ChatEntry {
    id: usize,
    message: AIMessage,
    error: Option<String>,
}

enum StreamEvent {
    Chunk(String),
    Done(arc_pdf_ai::Result<AIResponse>),
}

pub struct AiPanelState {
    host: AiHostSnapshot,
    entries: Vec<ChatEntry>,
    next_id: usize,
    input: String,
    template: Option<prompt::PromptTemplate>,
    selected_model: String,
    selected_provider: AIProviderType,
    response_language: Option<Language>,
    is_streaming: bool,
    stream_accumulated: String,
    streaming_entry_id: Option<usize>,
    document_id: String,
    history: HistoryManager,
    history_store: Arc<ChatHistoryStore>,
    outline_bar: Option<String>,
    show_clear_confirm: bool,
    menu_open: Option<PopupMenu>,
    context: PDFContext,
    stream_rx: Option<mpsc::Receiver<StreamEvent>>,
    pending_config: Option<ProviderConfig>,
    pending_messages: Option<Vec<AIMessage>>,
    active_response_type: AIResponseType,
    scroll_offset: f32,
    pub pending_go_to_page: Option<usize>,
    pub pending_outline: Option<String>,
}

impl Default for AiPanelState {
    fn default() -> Self {
        Self::new()
    }
}

impl AiPanelState {
    pub fn new() -> Self {
        let base_dir = dirs::app_support_dir().join("ChatHistory");
        let store = ChatHistoryStore::new(base_dir);
        store.evict_if_needed(100);
        let settings = ai_settings::ai_settings();
        let provider = parse_provider(&settings.provider);
        let model = settings
            .models
            .get(provider_name(provider))
            .cloned()
            .unwrap_or_else(|| models::default_models(provider)[0].clone());
        Self {
            host: AiHostSnapshot {
                title: String::new(),
                page_count: 0,
                current_page: 0,
                selected_text: None,
                page_texts: Arc::new(RwLock::new(Vec::new())),
                annotations: String::new(),
                bookmarks: String::new(),
            },
            entries: Vec::new(),
            next_id: 0,
            input: String::new(),
            template: None,
            selected_model: model,
            selected_provider: provider,
            response_language: parse_language(&settings.response_language),
            is_streaming: false,
            stream_accumulated: String::new(),
            streaming_entry_id: None,
            document_id: String::new(),
            history: HistoryManager::new(),
            history_store: Arc::new(store),
            outline_bar: None,
            show_clear_confirm: false,
            menu_open: None,
            context: PDFContext::default(),
            stream_rx: None,
            pending_config: None,
            pending_messages: None,
            active_response_type: AIResponseType::Chat,
            scroll_offset: 0.0,
            pending_go_to_page: None,
            pending_outline: None,
        }
    }

    pub fn page_texts(&self) -> Arc<RwLock<Vec<String>>> {
        self.host.page_texts.clone()
    }

    pub fn set_host(&mut self, host: AiHostSnapshot) {
        self.host = host;
    }

    /// Mirror old `setDocument`: switch per-document history.
    pub fn set_document(&mut self, id: String, ctx: &Context) {
        if self.document_id == id {
            return;
        }
        self.document_id = id.clone();
        self.history.switch_to_document(&id, &self.history_store);
        self.reload_entries();
        ctx.request_repaint();
    }

    fn reload_entries(&mut self) {
        self.entries = self
            .history
            .messages
            .iter()
            .filter(|message| {
                message.role != AIMessageRole::System && message.role != AIMessageRole::Tool
            })
            .map(|message| {
                let id = self.next_id;
                self.next_id += 1;
                ChatEntry {
                    id,
                    message: message.clone(),
                    error: None,
                }
            })
            .collect();
    }

    /// Prefetch all page text from the PDF actor, as in the old window.
    pub fn prefetch_page_texts(&mut self, actor: &arc_pdf_worker::PdfiumActor, page_count: usize) {
        let texts = self.host.page_texts.clone();
        let actor = actor.clone();
        std::thread::spawn(move || {
            let mut all = Vec::with_capacity(page_count);
            for page in 0..page_count {
                let model = futures::executor::block_on(actor.extract_text(
                    arc_pdf_model::PageId(page as u32),
                ));
                let text = match model {
                    Ok(Ok(model)) => model
                        .characters
                        .iter()
                        .map(|character| character.semantic_text.as_str())
                        .collect(),
                    _ => String::new(),
                };
                all.push(text);
            }
            if let Ok(mut guard) = texts.write() {
                *guard = all;
            }
        });
    }

    fn collect_context(&mut self) {
        let mut surrounding = String::new();
        let page_count = self.host.page_count.min(200);
        for page in 1..=page_count {
            if let Ok(text) = self.host.page_text(page, 4000) {
                if !text.is_empty() {
                    surrounding.push_str(&format!("[Page {page}] {text}\n"));
                }
            }
            if surrounding.len() >= 20_000 {
                break;
            }
        }
        self.context = PDFContext {
            selected_text: self.host.selected_text.clone(),
            page_number: Some(self.host.current_page),
            document_title: Some(self.host.title.clone()),
            context_string: if surrounding.is_empty() {
                None
            } else {
                Some(surrounding)
            },
        };
    }

    fn apply_action(&mut self, action: &str) {
        if let Some(template) = prompt::template_for(action) {
            self.input = prompt::display_text(&template);
            self.template = Some(template);
        }
    }

    fn request(&mut self, ctx: &Context) {
        if self.is_streaming {
            return;
        }
        let text = self.input.trim().to_string();
        if text.is_empty() {
            return;
        }
        let settings = ai_settings::ai_settings();
        let api_key = settings
            .api_keys
            .get(provider_name(self.selected_provider))
            .cloned()
            .unwrap_or_default();
        if api_key.is_empty() {
            self.push_error("No API key configured. Open Settings → AI Provider.");
            return;
        }

        self.collect_context();
        let template_values: Vec<(String, String)> = Vec::new();
        let resolved_type = self
            .template
            .as_ref()
            .map(|template| prompt::resolved_response_type(template, &template_values))
            .unwrap_or(AIResponseType::Chat);

        let system = service::build_system_messages(
            self.context.document_title.as_deref(),
            Some(resolved_type),
            self.response_language,
            None,
        );
        let mut messages = service::build_request_messages(
            &system,
            &self.history.messages,
            None,
            Some(&self.context),
        );
        messages.push(AIMessage::new(AIMessageRole::User, text.clone()));

        self.history
            .append(AIMessage::new(AIMessageRole::User, text), &self.history_store);
        let id = self.next_id;
        self.next_id += 1;
        self.entries.push(ChatEntry {
            id,
            message: AIMessage::new(AIMessageRole::Assistant, String::new()),
            error: None,
        });
        self.streaming_entry_id = Some(id);
        self.stream_accumulated.clear();
        self.is_streaming = true;
        self.input.clear();
        self.outline_bar = None;
        self.scroll_offset = f32::MAX;

        let config = ProviderConfig {
            provider: self.selected_provider,
            endpoint: self.selected_provider.default_endpoint().into(),
            api_key,
            model: self.selected_model.clone(),
            temperature: settings.temperature,
            max_tokens: self.selected_provider.max_tokens(),
        };
        self.active_response_type = resolved_type;
        self.run_round(config, messages, resolved_type);
        let _ = ctx;
    }

    fn run_round(
        &mut self,
        config: ProviderConfig,
        messages: Vec<AIMessage>,
        response_type: AIResponseType,
    ) {
        let (tx, rx) = mpsc::channel::<StreamEvent>();
        self.stream_rx = Some(rx);
        self.pending_config = Some(config.clone());
        self.pending_messages = Some(messages.clone());
        std::thread::spawn(move || {
            let result = futures::executor::block_on(provider::send_message_stream(
                &config,
                &messages,
                |event| {
                    let _ = tx.send(StreamEvent::Chunk(event.accumulated));
                },
            ));
            let _ = tx.send(StreamEvent::Done(result));
        });
        let _ = response_type;
    }

    fn execute_tools(&mut self, calls: &serde_json::Value) -> Vec<(String, serde_json::Value)> {
        let Some(array) = calls.as_array() else {
            return Vec::new();
        };
        let host = self.host.clone();
        let supports_vision = self.selected_provider.supports_vision();
        let ctx = ToolContext {
            title: host.title.clone(),
            page_count: host.page_count,
            file_path: String::new(),
            supports_vision,
            page_text: {
                let host = host.clone();
                Box::new(move |page, max| {
                    host.page_text(page, max)
                        .map_err(AIError::ToolExecutionFailed)
                })
            },
            search: {
                let host = host.clone();
                Box::new(move |query| {
                    host.search(query).map_err(AIError::ToolExecutionFailed)
                })
            },
            list_annotations: {
                let annotations = host.annotations.clone();
                Box::new(move |page| {
                    let lines: Vec<&str> = annotations
                        .lines()
                        .filter(|line| line.starts_with(&format!("Page {page} ")))
                        .collect();
                    Ok(if lines.is_empty() {
                        "No annotations on this page.".to_owned()
                    } else {
                        lines.join("\n")
                    })
                })
            },
            get_bookmarks: {
                let bookmarks = host.bookmarks.clone();
                Box::new(move || {
                    Ok(if bookmarks.is_empty() {
                        "No bookmarks.".to_owned()
                    } else {
                        bookmarks.clone()
                    })
                })
            },
            navigate: Box::new(|page| {
                Err(AIError::ToolExecutionFailed(format!("NAVIGATE:{page}")))
            }),
            render_page: Box::new(|_, _| {
                Err(AIError::ToolExecutionFailed("render_page unavailable".into()))
            }),
            process_document: {
                let host = host.clone();
                Box::new(move |action, range, _| {
                    let pages: Vec<usize> = range
                        .split(|c: char| !c.is_ascii_digit())
                        .filter_map(|part| part.parse::<usize>().ok())
                        .collect();
                    let pages = if pages.is_empty() {
                        vec![host.current_page]
                    } else {
                        pages
                    };
                    let mut text = String::new();
                    for page in pages {
                        if let Ok(value) = host.page_text(page, 4000) {
                            text.push_str(&value);
                            text.push('\n');
                        }
                    }
                    Ok(format!("{action} over {range}:\n{text}"))
                })
            },
        };
        let registry = tools::read_only_tools();
        let mut results = Vec::new();
        for call in array {
            let id = call
                .get("id")
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_string();
            let name = call
                .get("name")
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_string();
            let args = call
                .get("arguments")
                .cloned()
                .unwrap_or(serde_json::json!({}));
            if name == "go_to_page" {
                if let Some(page) = args.get("page").and_then(|value| value.as_u64()) {
                    self.pending_go_to_page = Some(page.saturating_sub(1) as usize);
                }
            }
            if let Some(tool) = registry.iter().find(|tool| tool.definition().name == name) {
                let result = futures::executor::block_on(tool.execute(&args, &ctx));
                let content = match result {
                    Ok(text) => tools::compress_tool_result(&text),
                    Err(error) => format!("Tool error: {error}"),
                };
                results.push((id, serde_json::Value::String(content)));
            }
        }
        results
    }

    fn finish_stream(
        &mut self,
        result: arc_pdf_ai::Result<AIResponse>,
        response_type: AIResponseType,
    ) {
        self.is_streaming = false;
        match result {
            Ok(response) => {
                if let Some(calls) = &response.tool_calls {
                    let tool_results = self.execute_tools(calls);
                    if !tool_results.is_empty() {
                        let mut messages = self.pending_messages.take().unwrap_or_default();
                        let mut assistant = AIMessage::new(AIMessageRole::Assistant, response.content);
                        assistant.tool_calls = Some(calls.clone());
                        messages.push(assistant);
                        for (id, content) in tool_results {
                            let mut tool_message = AIMessage::new(
                                AIMessageRole::Tool,
                                content.as_str().unwrap_or("").to_string(),
                            );
                            tool_message.tool_call_id = Some(id);
                            messages.push(tool_message);
                        }
                        if let Some(config) = self.pending_config.clone() {
                            self.streaming_entry_id = None;
                            self.is_streaming = true;
                            self.run_round(config, messages, response_type);
                        }
                        return;
                    }
                }
                let mut assistant =
                    AIMessage::new(AIMessageRole::Assistant, response.content.clone());
                assistant.content_type = Some(response_type);
                self.history.append(assistant.clone(), &self.history_store);
                if let Some(id) = self.streaming_entry_id {
                    if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) {
                        entry.message = assistant;
                    }
                }
                if response_type == AIResponseType::Outline {
                    self.outline_bar = Some(response.content);
                }
            }
            Err(error) => {
                self.history.remove_last(&self.history_store);
                self.entries
                    .retain(|entry| Some(entry.id) != self.streaming_entry_id);
                self.push_error(&error.to_string());
            }
        }
        self.streaming_entry_id = None;
        self.stream_accumulated.clear();
    }

    fn push_error(&mut self, message: &str) {
        let id = self.next_id;
        self.next_id += 1;
        self.entries.push(ChatEntry {
            id,
            message: AIMessage::new(AIMessageRole::Assistant, String::new()),
            error: Some(message.to_string()),
        });
    }

    fn cancel(&mut self) {
        self.is_streaming = false;
        self.stream_rx = None;
        self.streaming_entry_id = None;
        self.stream_accumulated.clear();
    }

    fn clear_history(&mut self) {
        self.history.clear(&self.history_store);
        self.entries.clear();
        self.show_clear_confirm = false;
    }

    fn select_model(&mut self, model: String) {
        let mut settings = ai_settings::ai_settings();
        settings
            .models
            .insert(provider_name(self.selected_provider).to_string(), model.clone());
        ai_settings::set_ai_settings(settings);
        self.selected_model = model;
        self.menu_open = None;
    }

    fn select_language(&mut self, language: Option<Language>) {
        let mut settings = ai_settings::ai_settings();
        settings.response_language = language
            .map(|language| language.language_code().to_string())
            .unwrap_or_else(|| "auto".into());
        ai_settings::set_ai_settings(settings);
        self.response_language = language;
        self.menu_open = None;
    }

    /// Poll streamed chunks and completion. Called every frame even when the
    /// panel is collapsed, so a request can finish in the background.
    pub fn poll(&mut self, ctx: &Context) {
        let mut done = None;
        let mut changed = false;
        if let Some(rx) = self.stream_rx.as_mut() {
            while let Ok(event) = rx.try_recv() {
                match event {
                    StreamEvent::Chunk(accumulated) => {
                        self.stream_accumulated = accumulated;
                        changed = true;
                    }
                    StreamEvent::Done(result) => {
                        done = Some(result);
                        changed = true;
                        break;
                    }
                }
            }
        }
        if let Some(result) = done {
            self.stream_rx = None;
            let response_type = self.active_response_type;
            self.finish_stream(result, response_type);
        }
        if changed {
            ctx.request_repaint();
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let dark = ui.visuals().dark_mode;
        let bg = if dark {
            Color32::from_rgb(0x1E, 0x1E, 0x1E)
        } else {
            Color32::from_rgb(0xF7, 0xF7, 0xF7)
        };
        let surface = if dark {
            Color32::from_rgb(0x2A, 0x2A, 0x2A)
        } else {
            Color32::WHITE
        };
        let fg = if dark {
            Color32::from_rgb(0xE7, 0xE7, 0xE7)
        } else {
            Color32::from_rgb(0x1D, 0x1D, 0x1F)
        };
        let muted = if dark {
            Color32::from_rgb(0x98, 0x98, 0x9D)
        } else {
            Color32::from_rgb(0x6E, 0x6E, 0x73)
        };
        let border = if dark {
            Color32::from_rgb(0x3A, 0x3A, 0x3A)
        } else {
            Color32::from_rgb(0xD6, 0xD6, 0xD8)
        };
        let user_bubble = if dark {
            Color32::from_rgba_unmultiplied(153, 230, 128, 71)
        } else {
            Color32::from_rgba_unmultiplied(153, 230, 128, 41)
        };

        let root = ui.max_rect();
        ui.painter().rect_filled(root, 0.0, bg);
        let mut cursor = root.min;

        // 1. Header: clear-history trash button, 24x24, right aligned.
        let header = Rect::from_min_size(
            Pos2::new(root.min.x, cursor.y + 4.0),
            Vec2::new(root.width(), 28.0),
        );
        let clear_rect = Rect::from_center_size(
            Pos2::new(header.max.x - 12.0 - 12.0, header.center().y),
            Vec2::splat(24.0),
        );
        let clear = ui.interact(
            clear_rect,
            ui.make_persistent_id("ai-clear-history"),
            Sense::click(),
        );
        if clear.hovered() {
            ui.painter()
                .rect_filled(clear_rect, 6.0, Color32::from_black_alpha(26));
        }
        ui.painter().text(
            clear_rect.center(),
            egui::Align2::CENTER_CENTER,
            "⌫",
            FontId::proportional(16.0),
            fg,
        );
        if clear.clicked() {
            self.show_clear_confirm = true;
        }
        cursor.y = header.max.y;

        // 2. Clear-history confirmation strip.
        if self.show_clear_confirm {
            let strip = Rect::from_min_size(
                Pos2::new(root.min.x + 12.0, cursor.y),
                Vec2::new(root.width() - 24.0, 32.0),
            );
            ui.painter().rect_filled(strip, 8.0, surface);
            ui.painter().rect_stroke(
                strip,
                8.0,
                egui::Stroke::new(1.0, border),
                egui::StrokeKind::Inside,
            );
            ui.painter().text(
                Pos2::new(strip.min.x + 8.0, strip.center().y),
                egui::Align2::LEFT_CENTER,
                "Clear this conversation?",
                FontId::proportional(11.0),
                fg,
            );
            let cancel = ui.interact(
                Rect::from_min_size(
                    Pos2::new(strip.max.x - 76.0, strip.min.y),
                    Vec2::new(40.0, 32.0),
                ),
                ui.make_persistent_id("ai-clear-cancel"),
                Sense::click(),
            );
            ui.painter().text(
                cancel.rect.center(),
                egui::Align2::CENTER_CENTER,
                "Cancel",
                FontId::proportional(11.0),
                muted,
            );
            if cancel.clicked() {
                self.show_clear_confirm = false;
            }
            let confirm = ui.interact(
                Rect::from_min_size(
                    Pos2::new(strip.max.x - 36.0, strip.min.y),
                    Vec2::new(32.0, 32.0),
                ),
                ui.make_persistent_id("ai-clear-confirm"),
                Sense::click(),
            );
            ui.painter().text(
                confirm.rect.center(),
                egui::Align2::CENTER_CENTER,
                "Clear",
                FontId::proportional(11.0),
                Color32::from_rgb(60, 200, 120),
            );
            if confirm.clicked() {
                self.clear_history();
            }
            cursor.y = strip.max.y + 4.0;
        }

        // 3. Message list, scrollable, 12pt gutter, 16pt gap.
        let list_bottom = root.max.y - 90.0;
        let list_rect = Rect::from_min_max(
            Pos2::new(root.min.x, cursor.y),
            Pos2::new(root.max.x, list_bottom.max(cursor.y + 20.0)),
        );
        let entries = self.entries.clone();
        let streaming = self.streaming_entry_id;
        let accumulated = self.stream_accumulated.clone();
        let mut scroll_offset = self.scroll_offset;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(list_rect)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
            |ui| {
                let output = ArcScrollArea::vertical()
                    .id_salt("ai-message-list")
                    .auto_shrink([false, true])
                    .vertical_scroll_offset(scroll_offset)
                    .show_output(ui, |ui| {
                        ui.add_space(8.0);
                        for entry in &entries {
                            let is_streaming = streaming == Some(entry.id);
                            let text = if is_streaming {
                                accumulated.as_str()
                            } else {
                                entry.message.display()
                            };
                            render_message(
                                ui,
                                entry,
                                text,
                                is_streaming,
                                surface,
                                fg,
                                muted,
                                border,
                                user_bubble,
                                ctx,
                            );
                            ui.add_space(16.0);
                        }
                    });
                scroll_offset = output.state.clamped_offset().y;
            },
        );
        // Scroll to bottom when a new stream chunk arrives.
        if self.is_streaming {
            scroll_offset = f32::MAX;
        }
        self.scroll_offset = scroll_offset;
        cursor.y = list_rect.max.y;

        // 4. Suggested actions strip: six 30pt pills.
        let actions_rect = Rect::from_min_size(
            Pos2::new(root.min.x + 12.0, cursor.y),
            Vec2::new(root.width() - 24.0, 36.0),
        );
        let mut action_x = actions_rect.min.x;
        for (action, label) in SUGGESTED_ACTIONS {
            let text_width = ctx.fonts_mut(|fonts| {
                fonts.layout_no_wrap(label.to_string(), FontId::proportional(11.0), fg)
                    .rect
                    .width()
            });
            let pill = Rect::from_min_size(
                Pos2::new(action_x, actions_rect.center().y - 15.0),
                Vec2::new(text_width + 16.0, 30.0),
            );
            let response = ui.interact(
                pill,
                ui.make_persistent_id(("ai-action", action)),
                Sense::click(),
            );
            ui.painter().rect_stroke(
                pill,
                8.0,
                egui::Stroke::new(1.0, border),
                egui::StrokeKind::Inside,
            );
            ui.painter().text(
                pill.center(),
                egui::Align2::CENTER_CENTER,
                label,
                FontId::proportional(11.0),
                fg,
            );
            if response.clicked() {
                self.apply_action(action);
                ctx.request_repaint();
            }
            action_x += pill.width() + 8.0;
            if action_x + 40.0 > actions_rect.max.x {
                break;
            }
        }
        cursor.y = actions_rect.max.y;

        // 5. Outline insert bar.
        if let Some(markdown) = self.outline_bar.clone() {
            let bar = Rect::from_min_size(
                Pos2::new(root.min.x + 12.0, cursor.y),
                Vec2::new(root.width() - 24.0, 44.0),
            );
            ui.painter().text(
                Pos2::new(bar.min.x + 8.0, bar.center().y),
                egui::Align2::LEFT_CENTER,
                "Insert generated outline?",
                FontId::proportional(11.0),
                muted,
            );
            let cancel = ui.interact(
                Rect::from_min_size(
                    Pos2::new(bar.max.x - 88.0, bar.center().y - 14.0),
                    Vec2::new(40.0, 28.0),
                ),
                ui.make_persistent_id("ai-outline-cancel"),
                Sense::click(),
            );
            ui.painter().text(
                cancel.rect.center(),
                egui::Align2::CENTER_CENTER,
                "Cancel",
                FontId::proportional(11.0),
                muted,
            );
            let insert = ui.interact(
                Rect::from_min_size(
                    Pos2::new(bar.max.x - 80.0, bar.center().y - 14.0),
                    Vec2::new(72.0, 28.0),
                ),
                ui.make_persistent_id("ai-outline-insert"),
                Sense::click(),
            );
            ui.painter().rect_filled(insert.rect, 6.0, ACCENT);
            ui.painter().text(
                insert.rect.center(),
                egui::Align2::CENTER_CENTER,
                "Insert Outline",
                FontId::proportional(11.0),
                Color32::WHITE,
            );
            if cancel.clicked() {
                self.outline_bar = None;
            }
            if insert.clicked() {
                self.outline_bar = None;
                self.pending_outline = Some(markdown);
            }
            cursor.y = bar.max.y + 4.0;
        }

        // 6. Input area, 10pt radius, 8pt padding.
        let input_rect = Rect::from_min_size(
            Pos2::new(root.min.x + 12.0, cursor.y + 4.0),
            Vec2::new(root.width() - 24.0, 68.0),
        );
        ui.painter().rect_filled(input_rect, 10.0, surface);
        ui.painter().rect_stroke(
            input_rect,
            10.0,
            egui::Stroke::new(1.0, border),
            egui::StrokeKind::Inside,
        );
        let text_rect = Rect::from_min_size(
            Pos2::new(input_rect.min.x + 8.0, input_rect.min.y + 8.0),
            Vec2::new(input_rect.width() - 16.0, 28.0),
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(text_rect)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
            |ui| {
                let response = ui.add(
                    TextEdit::singleline(&mut self.input)
                        .hint_text("Ask about this document…")
                        .font(FontId::proportional(13.0))
                        .text_color(fg)
                        .desired_width(text_rect.width())
                        .frame(egui::Frame::new()),
                );
                if response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                    self.request(ctx);
                }
                if response.clicked() {
                    response.request_focus();
                }
            },
        );

        let row_y = input_rect.min.y + 38.0;
        let model = ui.interact(
            Rect::from_min_size(
                Pos2::new(input_rect.min.x + 8.0, row_y),
                Vec2::new(120.0, 24.0),
            ),
            ui.make_persistent_id("ai-model-button"),
            Sense::click(),
        );
        ui.painter().text(
            model.rect.min + Vec2::new(0.0, 12.0),
            egui::Align2::LEFT_CENTER,
            self.selected_model.as_str(),
            FontId::proportional(11.0),
            fg,
        );
        if model.clicked() {
            self.menu_open = if self.menu_open == Some(PopupMenu::Model) {
                None
            } else {
                Some(PopupMenu::Model)
            };
        }
        let language_label = self
            .response_language
            .map(|language| language.display_name().to_string())
            .unwrap_or_else(|| "Auto".to_owned());
        let language = ui.interact(
            Rect::from_min_size(
                Pos2::new(model.rect.max.x + 8.0, row_y),
                Vec2::new(70.0, 24.0),
            ),
            ui.make_persistent_id("ai-language-button"),
            Sense::click(),
        );
        ui.painter().text(
            language.rect.min + Vec2::new(0.0, 12.0),
            egui::Align2::LEFT_CENTER,
            language_label,
            FontId::proportional(11.0),
            muted,
        );
        if language.clicked() {
            self.menu_open = if self.menu_open == Some(PopupMenu::Language) {
                None
            } else {
                Some(PopupMenu::Language)
            };
        }
        let action_rect = Rect::from_min_size(
            Pos2::new(input_rect.max.x - 88.0, row_y),
            Vec2::new(80.0, 28.0),
        );
        let action = ui.interact(
            action_rect,
            ui.make_persistent_id(if self.is_streaming {
                "ai-cancel-button"
            } else {
                "ai-send-button"
            }),
            Sense::click(),
        );
        let enabled = !self.input.trim().is_empty();
        ui.painter().rect_filled(
            action_rect,
            6.0,
            if self.is_streaming {
                Color32::from_black_alpha(140)
            } else if enabled {
                ACCENT
            } else {
                Color32::from_black_alpha(51)
            },
        );
        ui.painter().text(
            action_rect.center(),
            egui::Align2::CENTER_CENTER,
            if self.is_streaming { "Stop" } else { "Send  →" },
            FontId::proportional(11.0),
            Color32::WHITE,
        );
        if action.clicked() {
            if self.is_streaming {
                self.cancel();
            } else {
                self.request(ctx);
            }
        }

        // 7. Model / language popup, shown above the input row.
        if let Some(menu) = self.menu_open {
            let items: Vec<String> = match menu {
                PopupMenu::Model => models::models_for(self.selected_provider)
                    .into_iter()
                    .map(|model| model.display_name)
                    .collect(),
                PopupMenu::Language => std::iter::once("Auto".to_owned())
                    .chain(Language::ALL.iter().map(|language| language.display_name().to_owned()))
                    .collect(),
            };
            let row_h = 30.0;
            let popup = Rect::from_min_max(
                Pos2::new(root.min.x + 12.0, (input_rect.min.y - 8.0 - row_h * items.len() as f32).max(root.min.y)),
                Pos2::new(root.max.x - 12.0, input_rect.min.y - 8.0),
            );
            ui.painter().rect_filled(popup, 10.0, surface);
            ui.painter().rect_stroke(
                popup,
                10.0,
                egui::Stroke::new(1.0, border),
                egui::StrokeKind::Inside,
            );
            for (index, label) in items.iter().enumerate() {
                let row = Rect::from_min_size(
                    Pos2::new(popup.min.x, popup.min.y + index as f32 * row_h),
                    Vec2::new(popup.width(), row_h),
                );
                let response = ui.interact(
                    row,
                    ui.make_persistent_id(("ai-menu", menu, index)),
                    Sense::click(),
                );
                if response.hovered() {
                    ui.painter()
                        .rect_filled(row, 4.0, Color32::from_black_alpha(20));
                }
                ui.painter().text(
                    Pos2::new(row.min.x + 12.0, row.center().y),
                    egui::Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(12.0),
                    fg,
                );
                if response.clicked() {
                    match menu {
                        PopupMenu::Model => {
                            if let Some(model) = models::models_for(self.selected_provider).get(index) {
                                self.select_model(model.id.clone());
                            }
                        }
                        PopupMenu::Language => {
                            let language = if index == 0 {
                                None
                            } else {
                                Language::ALL.get(index - 1).copied()
                            };
                            self.select_language(language);
                        }
                    }
                }
            }
        }
    }
}

fn render_message(
    ui: &mut Ui,
    entry: &ChatEntry,
    text: &str,
    streaming: bool,
    surface: Color32,
    fg: Color32,
    muted: Color32,
    border: Color32,
    user_bubble: Color32,
    ctx: &Context,
) {
    let is_user = entry.message.role == AIMessageRole::User;
    let max_width = ui.available_width().min(400.0);
    let galley = ctx.fonts_mut(|fonts| {
        fonts.layout_job(egui::text::LayoutJob::simple(
            text.to_owned(),
            FontId::proportional(12.0),
            fg,
            max_width - 16.0,
        ))
    });
    let bubble_height = galley.rect.height() + 16.0 + if streaming { 14.0 } else { 0.0 };
    let bubble = Rect::from_min_size(
        Pos2::new(
            if is_user {
                ui.max_rect().max.x - max_width
            } else {
                ui.max_rect().min.x
            },
            ui.cursor().min.y,
        ),
        Vec2::new(max_width, bubble_height),
    );
    ui.painter().rect_filled(
        bubble,
        10.0,
        if is_user { user_bubble } else { surface },
    );
    ui.painter().rect_stroke(
        bubble,
        10.0,
        egui::Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    render_markdown(
        ui,
        Rect::from_min_size(bubble.min + Vec2::new(8.0, 8.0), Vec2::new(bubble.width() - 16.0, galley.rect.height())),
        text,
        fg,
    );
    if streaming {
        ui.painter().text(
            Pos2::new(bubble.min.x + 8.0, bubble.max.y - 9.0),
            egui::Align2::LEFT_CENTER,
            "▍",
            FontId::proportional(11.0),
            muted,
        );
    }
    ui.advance_cursor_after_rect(bubble);
    if !is_user && entry.error.is_none() {
        ui.painter().text(
            Pos2::new(bubble.min.x + 4.0, ui.cursor().min.y + 6.0),
            egui::Align2::LEFT_CENTER,
            "Assistant",
            FontId::proportional(10.0),
            muted,
        );
        ui.add_space(12.0);
    }
    if let Some(error) = &entry.error {
        let error_rect = Rect::from_min_size(
            Pos2::new(bubble.min.x, ui.cursor().min.y),
            Vec2::new(bubble.width(), 30.0),
        );
        ui.painter().rect_filled(
            error_rect,
            8.0,
            Color32::from_rgba_unmultiplied(60, 200, 120, 31),
        );
        ui.painter().text(
            Pos2::new(error_rect.min.x + 8.0, error_rect.center().y),
            egui::Align2::LEFT_CENTER,
            error,
            FontId::proportional(11.0),
            Color32::from_rgb(60, 200, 120),
        );
        ui.advance_cursor_after_rect(error_rect);
    }
    let copy = ui.interact(
        Rect::from_min_size(Pos2::new(bubble.min.x + 4.0, ui.cursor().min.y), Vec2::new(30.0, 14.0)),
        ui.make_persistent_id(("ai-copy", entry.id)),
        Sense::click(),
    );
    ui.painter().text(
        copy.rect.min + Vec2::new(0.0, 7.0),
        egui::Align2::LEFT_CENTER,
        "Copy",
        FontId::proportional(10.0),
        muted,
    );
    if copy.clicked() {
        let content = if streaming {
            text.to_string()
        } else {
            entry.message.display().to_string()
        };
        ctx.copy_text(content);
    }
    if entry.message.role == AIMessageRole::Assistant {
        let speak = ui.interact(
            Rect::from_min_size(
                Pos2::new(copy.rect.max.x + 8.0, copy.rect.min.y),
                Vec2::new(32.0, 14.0),
            ),
            ui.make_persistent_id(("ai-speak", entry.id)),
            Sense::click(),
        );
        ui.painter().text(
            speak.rect.min + Vec2::new(0.0, 7.0),
            egui::Align2::LEFT_CENTER,
            "Speak",
            FontId::proportional(10.0),
            muted,
        );
        if speak.clicked() {
            let content = entry.message.display().to_string();
            std::thread::spawn(move || {
                let _ = std::process::Command::new("say").arg(content).status();
            });
        }
    }
    ui.advance_cursor_after_rect(Rect::from_min_size(
        ui.cursor().min,
        Vec2::new(ui.available_width().max(1.0), 14.0),
    ));
}

/// Minimal markdown rendering, matching old `render_markdown`: headings,
/// bold/inline code text, bullet lists and fenced code blocks.
fn render_markdown(ui: &mut Ui, rect: Rect, text: &str, fg: Color32) {
    let mut y = rect.min.y;
    let mut in_code_block = false;
    let mut code_lines: Vec<String> = Vec::new();
    let flush_code = |ui: &mut Ui, lines: &mut Vec<String>, y: &mut f32| {
        if lines.is_empty() {
            return;
        }
        let height = lines.len() as f32 * 15.0 + 8.0;
        ui.painter().rect_filled(
            Rect::from_min_size(Pos2::new(rect.min.x, *y), Vec2::new(rect.width(), height)),
            6.0,
            Color32::from_black_alpha(20),
        );
        for (index, line) in lines.iter().enumerate() {
            ui.painter().text(
                Pos2::new(rect.min.x + 4.0, *y + 4.0 + index as f32 * 15.0 + 7.5),
                egui::Align2::LEFT_CENTER,
                line,
                FontId::monospace(11.0),
                fg,
            );
        }
        *y += height + 2.0;
        lines.clear();
    };
    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") {
            if in_code_block {
                flush_code(ui, &mut code_lines, &mut y);
                in_code_block = false;
            } else {
                in_code_block = true;
            }
            continue;
        }
        if in_code_block {
            code_lines.push(raw.to_string());
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        let is_heading = trimmed.starts_with('#');
        let is_bullet = trimmed.starts_with("- ") || trimmed.starts_with("* ");
        let is_table = trimmed.starts_with('|') && trimmed.ends_with('|');
        if is_table
            && trimmed
                .chars()
                .filter(|character| *character == '-' || *character == '|')
                .count()
                == trimmed.len()
        {
            continue;
        }
        let body = if is_heading {
            trimmed.trim_start_matches('#').trim_start()
        } else if is_bullet {
            trimmed.trim_start_matches("- ").trim_start_matches("* ")
        } else {
            trimmed
        };
        let label = if is_bullet {
            format!("• {body}")
        } else {
            body.to_string()
        };
        let font = if is_heading {
            FontId::proportional(14.0)
        } else if is_table {
            FontId::monospace(11.0)
        } else {
            FontId::proportional(12.0)
        };
        ui.painter().text(
            Pos2::new(rect.min.x, y + 8.5),
            egui::Align2::LEFT_CENTER,
            label,
            font,
            fg,
        );
        y += if is_heading { 19.0 } else { 17.0 };
    }
    flush_code(ui, &mut code_lines, &mut y);
}

fn parse_provider(name: &str) -> AIProviderType {
    match name {
        "anthropic" => AIProviderType::Anthropic,
        "google" => AIProviderType::Google,
        "deepseek" => AIProviderType::Deepseek,
        "glm" => AIProviderType::Glm,
        "grok" => AIProviderType::Grok,
        _ => AIProviderType::Openai,
    }
}

fn provider_name(provider: AIProviderType) -> &'static str {
    match provider {
        AIProviderType::Openai => "openai",
        AIProviderType::Anthropic => "anthropic",
        AIProviderType::Google => "google",
        AIProviderType::Deepseek => "deepseek",
        AIProviderType::Glm => "glm",
        AIProviderType::Grok => "grok",
    }
}

fn parse_language(name: &str) -> Option<Language> {
    if name == "auto" || name.is_empty() {
        return None;
    }
    Language::ALL
        .iter()
        .copied()
        .find(|language| language.language_code() == name)
}

mod dirs {
    use std::path::PathBuf;
    pub fn app_support_dir() -> PathBuf {
        #[cfg(target_os = "macos")]
        {
            if let Ok(home) = std::env::var("HOME") {
                return PathBuf::from(home).join("Library/Application Support/Arc PDF");
            }
        }
        PathBuf::from(".")
    }
}
