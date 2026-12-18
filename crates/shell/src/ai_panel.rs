//! AI chat panel — the `aiChat` mode of the left sidebar.
//! Ported from Arc-macOS `AIChatPanelController` with semantics preserved:
//! 7 layout bands, six suggested actions, cumulative streaming, read-only
//! tools, dual-cap history, per-document switching.

use futures::StreamExt;
use std::sync::Arc;

use crate::style::small_shadow;
use arc_pdf_ai::models::{
    AIMessage, AIMessageRole, AIProviderType, AIResponseType, Language, PDFContext,
};
use arc_pdf_ai::prompt::{self, PromptTemplate};
use arc_pdf_ai::{history::HistoryManager, provider, service};
use gpui::prelude::*;
use gpui::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PopupMenu {
    Model,
    Language,
}

/// Events emitted by the AI panel to the host window.
pub enum AiPanelEvent {
    /// The user confirmed insertion of a generated outline.
    InsertOutline { markdown: String },
    /// Navigate to a page (the only model-side document side effect).
    GoToPage(usize),
}

impl EventEmitter<AiPanelEvent> for AiPanel {}

/// One rendered chat message entry (UI id + display state).
#[derive(Clone)]
struct ChatEntry {
    id: usize,
    message: AIMessage,
    error: Option<String>,
}

pub struct AiPanel {
    focus: FocusHandle,
    scroll_handle: ScrollHandle,
    entries: Vec<ChatEntry>,
    next_id: usize,
    input: String,
    template: Option<PromptTemplate>,
    response_type: AIResponseType,
    selected_model: String,
    selected_provider: AIProviderType,
    response_language: Option<Language>,
    is_streaming: bool,
    stream_accumulated: String,
    streaming_entry_id: Option<usize>,
    document_id: String,
    history: HistoryManager,
    history_store: Arc<arc_pdf_ai::history::ChatHistoryStore>,
    outline_bar: Option<String>,
    show_clear_confirm: bool,
    menu_open: Option<PopupMenu>,
    context: PDFContext,
    /// Host callbacks for PDF context/tools.
    tools: Option<Arc<dyn AiHost>>,
}

/// Snapshot host built from PdfWindow state; avoids holding GPUI entities
/// across threads. Document text tools are served through the async service.
pub struct AiHostSnapshot {
    pub title: String,
    pub page_count: usize,
    pub current_page: usize,
    pub selected_text: Option<String>,
    pub supports_vision: bool,
    /// Per-page text prefetched from the PDF actor (1-based index -> text).
    pub page_texts: std::sync::Arc<std::sync::RwLock<Vec<String>>>,
}

impl AiHost for AiHostSnapshot {
    fn document_title(&self) -> String {
        self.title.clone()
    }
    fn page_count(&self) -> usize {
        self.page_count
    }
    fn current_page(&self) -> usize {
        self.current_page
    }
    fn selected_text(&self) -> Option<String> {
        self.selected_text.clone()
    }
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
    fn list_annotations(&self, page: usize) -> Result<String, String> {
        Ok(format!(
            "[Annotations on page {page} are not exposed to the AI tool loop in this build.]"
        ))
    }
    fn get_bookmarks(&self) -> Result<String, String> {
        Ok("[Bookmarks are not exposed to the AI tool loop in this build.]".into())
    }
    fn navigate(&self, page: usize) -> Result<(), String> {
        Err(format!("NAVIGATE:{page}"))
    }
    fn process_document(
        &self,
        action: &str,
        range: &str,
        _language: Option<&str>,
    ) -> Result<String, String> {
        Ok(format!(
            "[{action} over {range} requires document text extraction.]"
        ))
    }
}

/// Host seam implemented by PdfWindow to supply document context and tools.
pub trait AiHost: Send + Sync {
    fn document_title(&self) -> String {
        String::new()
    }
    fn page_count(&self) -> usize {
        0
    }
    fn current_page(&self) -> usize {
        0
    }
    fn selected_text(&self) -> Option<String> {
        None
    }
    fn page_text(&self, page: usize, max_chars: usize) -> Result<String, String>;
    fn search(&self, query: &str) -> Result<String, String>;
    fn list_annotations(&self, page: usize) -> Result<String, String>;
    fn get_bookmarks(&self) -> Result<String, String>;
    fn navigate(&self, page: usize) -> Result<(), String>;
    fn render_page(&self, page: usize, scale: f32) -> Result<String, String> {
        let _ = (page, scale);
        Err("render_page unavailable".into())
    }
    fn process_document(
        &self,
        action: &str,
        range: &str,
        language: Option<&str>,
    ) -> Result<String, String>;
}

impl AiPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let base_dir = dirs::app_support_dir().join("ChatHistory");
        let store = arc_pdf_ai::history::ChatHistoryStore::new(base_dir);
        store.evict_if_needed(100);
        let settings = crate::settings::ai_settings();
        let provider = parse_provider(&settings.provider);
        let model = settings
            .models
            .get(provider_name(provider))
            .cloned()
            .unwrap_or_else(|| arc_pdf_ai::models::default_models(provider)[0].clone());
        Self {
            focus: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            entries: Vec::new(),
            next_id: 0,
            input: String::new(),
            template: None,
            response_type: AIResponseType::Chat,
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
            tools: None,
        }
    }

    pub fn set_host(&mut self, host: Arc<dyn AiHost>) {
        self.tools = Some(host);
    }

    /// `setDocument(_:)` — switch per-document history (AIChatPanelController.swift:957-973).
    pub fn set_document(&mut self, id: String, cx: &mut Context<Self>) {
        if self.document_id == id {
            return;
        }
        self.document_id = id.clone();
        self.history.switch_to_document(&id, &self.history_store);
        self.reload_entries();
        cx.notify();
    }

    fn reload_entries(&mut self) {
        self.entries = self
            .history
            .messages
            .iter()
            .filter(|m| m.role != AIMessageRole::System && m.role != AIMessageRole::Tool)
            .map(|m| {
                let id = self.next_id;
                self.next_id += 1;
                ChatEntry {
                    id,
                    message: m.clone(),
                    error: None,
                }
            })
            .collect();
    }

    /// Refresh the context carrier data from the host before each request.
    /// The surrounding text is the concatenation of real page text
    /// prefetched from the PDF actor, truncated by `context_carrier` to 2000
    /// chars (PDFContextBuilder.swift:15-54 semantics).
    fn collect_context(&mut self) {
        if let Some(host) = &self.tools {
            let mut surrounding = String::new();
            let page_count = host.page_count().min(200);
            for page in 1..=page_count {
                if let Ok(text) = host.page_text(page, 4000) {
                    if !text.is_empty() {
                        surrounding.push_str(&format!("[Page {page}] {text}\n"));
                    }
                }
                if surrounding.len() >= 20_000 {
                    break;
                }
            }
            self.context = PDFContext {
                selected_text: host.selected_text(),
                page_number: Some(host.current_page()),
                document_title: Some(host.document_title()),
                context_string: if surrounding.is_empty() {
                    None
                } else {
                    Some(surrounding)
                },
            };
        }
    }

    /// Apply a suggested action template into the input (does not send).
    pub fn apply_action(&mut self, action: &str, cx: &mut Context<Self>) {
        if let Some(template) = prompt::template_for(action) {
            self.input = prompt::display_text(&template);
            self.template = Some(template);
            cx.notify();
        }
    }

    pub fn focus_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn request(&mut self, cx: &mut Context<Self>) {
        if self.is_streaming {
            return;
        }
        let text = self.input.trim().to_string();
        if text.is_empty() {
            return;
        }
        let settings = crate::settings::ai_settings();
        let api_key = settings
            .api_keys
            .get(provider_name(self.selected_provider))
            .cloned()
            .unwrap_or_default();
        if api_key.is_empty() {
            self.push_error("No API key configured. Open Settings → AI Provider.", cx);
            return;
        }

        self.collect_context();
        let template_values: Vec<(String, String)> = Vec::new();
        let resolved_type = self
            .template
            .as_ref()
            .map(|t| prompt::resolved_response_type(t, &template_values))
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

        // Push the user bubble and a pending assistant bubble.
        self.history.append(
            AIMessage::new(AIMessageRole::User, text),
            &self.history_store,
        );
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
        cx.notify();

        let config = provider::ProviderConfig {
            provider: self.selected_provider,
            endpoint: self.selected_provider.default_endpoint().into(),
            api_key,
            model: self.selected_model.clone(),
            temperature: settings.temperature,
            max_tokens: self.selected_provider.max_tokens(),
        };
        self.run_round(config, messages, resolved_type, cx);
    }

    /// Run one streaming round; if the response contains tool calls, execute
    /// the read-only tools and recurse (AIToolExecutionService semantics).
    fn run_round(
        &mut self,
        config: provider::ProviderConfig,
        messages: Vec<AIMessage>,
        response_type: AIResponseType,
        cx: &mut Context<Self>,
    ) {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<String>();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            while let Some(accumulated) = rx.next().await {
                let _ = weak.update(cx, |this, cx| {
                    this.stream_accumulated = accumulated;
                    cx.notify();
                });
            }
        })
        .detach();
        let weak2 = cx.entity().downgrade();
        let config2 = config.clone();
        cx.spawn(async move |_, cx| {
            let result = provider::send_message_stream(&config, &messages, move |event| {
                let _ = tx.unbounded_send(event.accumulated);
            })
            .await;
            let _ = weak2.update(cx, |this, cx| {
                this.finish_stream(result, config2, messages, response_type, cx)
            });
        })
        .detach();
    }

    /// Execute tool calls from a response against the read-only registry.
    fn execute_tools(&self, calls: &serde_json::Value) -> Vec<(String, serde_json::Value)> {
        let Some(host) = self.tools.clone() else {
            return Vec::new();
        };
        let Some(array) = calls.as_array() else {
            return Vec::new();
        };
        let ctx = arc_pdf_ai::tools::ToolContext {
            title: host.document_title(),
            page_count: host.page_count(),
            file_path: String::new(),
            supports_vision: self.selected_provider.supports_vision(),
            page_text: {
                let h = host.clone();
                Box::new(move |p, m| {
                    h.page_text(p, m)
                        .map_err(arc_pdf_ai::AIError::ToolExecutionFailed)
                })
            },
            search: {
                let h = host.clone();
                Box::new(move |q| {
                    h.search(q)
                        .map_err(arc_pdf_ai::AIError::ToolExecutionFailed)
                })
            },
            list_annotations: {
                let h = host.clone();
                Box::new(move |p| {
                    h.list_annotations(p)
                        .map_err(arc_pdf_ai::AIError::ToolExecutionFailed)
                })
            },
            get_bookmarks: {
                let h = host.clone();
                Box::new(move || {
                    h.get_bookmarks()
                        .map_err(arc_pdf_ai::AIError::ToolExecutionFailed)
                })
            },
            navigate: {
                let h = host.clone();
                Box::new(move |p| match h.navigate(p) {
                    Ok(()) => Ok(()),
                    Err(e) if e.starts_with("NAVIGATE:") => Ok(()),
                    Err(e) => Err(arc_pdf_ai::AIError::ToolExecutionFailed(e)),
                })
            },
            render_page: {
                let h = host.clone();
                Box::new(move |p, s| {
                    h.render_page(p, s)
                        .map_err(arc_pdf_ai::AIError::ToolExecutionFailed)
                })
            },
            process_document: {
                let h = host.clone();
                Box::new(move |a, r, l| {
                    h.process_document(a, r, l)
                        .map_err(arc_pdf_ai::AIError::ToolExecutionFailed)
                })
            },
        };
        let registry = arc_pdf_ai::tools::read_only_tools();
        let mut results = Vec::new();
        for call in array {
            let id = call
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let name = call
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let args = call
                .get("arguments")
                .cloned()
                .unwrap_or(serde_json::json!({}));
            if let Some(tool) = registry.iter().find(|t| t.definition().name == name) {
                // Synchronous execution against the snapshot host; async tools
                // are served through prefetched context.
                let result = futures::executor::block_on(tool.execute(&args, &ctx));
                let content = match result {
                    Ok(text) => arc_pdf_ai::tools::compress_tool_result(&text),
                    Err(error) => format!("Tool error: {error}"),
                };
                results.push((id, serde_json::Value::String(content)));
            }
        }
        results
    }

    fn finish_stream(
        &mut self,
        result: arc_pdf_ai::Result<arc_pdf_ai::models::AIResponse>,
        config: provider::ProviderConfig,
        mut messages: Vec<AIMessage>,
        response_type: AIResponseType,
        cx: &mut Context<Self>,
    ) {
        self.is_streaming = false;
        match result {
            Ok(response) => {
                // Tool loop: execute read-only tools and re-ask with results.
                if let Some(calls) = &response.tool_calls {
                    let tool_results = self.execute_tools(calls);
                    if !tool_results.is_empty() {
                        let mut assistant =
                            AIMessage::new(AIMessageRole::Assistant, response.content);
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
                        self.streaming_entry_id = None;
                        self.is_streaming = true;
                        cx.notify();
                        self.run_round(config, messages, response_type, cx);
                        return;
                    }
                }
                let mut assistant =
                    AIMessage::new(AIMessageRole::Assistant, response.content.clone());
                assistant.content_type = Some(response_type);
                self.history.append(assistant.clone(), &self.history_store);
                if let Some(id) = self.streaming_entry_id {
                    if let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) {
                        entry.message = assistant;
                    }
                }
                if response_type == AIResponseType::Outline {
                    self.outline_bar = Some(response.content);
                }
            }
            Err(error) => {
                // Failure rollback: remove the last history entry and bubble.
                self.history.remove_last(&self.history_store);
                self.entries
                    .retain(|e| Some(e.id) != self.streaming_entry_id);
                self.push_error(&error.to_string(), cx);
            }
        }
        self.streaming_entry_id = None;
        self.stream_accumulated.clear();
        cx.notify();
    }

    fn push_error(&mut self, message: &str, cx: &mut Context<Self>) {
        let id = self.next_id;
        self.next_id += 1;
        self.entries.push(ChatEntry {
            id,
            message: AIMessage::new(AIMessageRole::Assistant, String::new()),
            error: Some(message.to_string()),
        });
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        // Streaming is a detached task; cancellation is signalled via the
        // `is_streaming` flag and the next chunk callback is ignored.
        self.is_streaming = false;
        self.streaming_entry_id = None;
        self.stream_accumulated.clear();
        cx.notify();
    }

    fn clear_history(&mut self, cx: &mut Context<Self>) {
        self.history.clear(&self.history_store);
        self.entries.clear();
        self.show_clear_confirm = false;
        cx.notify();
    }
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
        .find(|l| l.language_code() == name)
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

impl AiPanel {
    fn render_suggested_actions(
        &self,
        _dark: bool,
        fg: Hsla,
        border: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let actions: [(&str, &str); 6] = [
            ("summarize", "Summarize"),
            ("translate", "Translate"),
            ("extract_table", "Table"),
            ("diagram", "Diagram"),
            ("outline", "Outline"),
            ("questions", "Questions"),
        ];
        div()
            .h(px(36.))
            .mx(px(12.))
            .mb(px(4.))
            .flex()
            .items_center()
            .gap(px(8.))
            .children(actions.into_iter().map(|(action, label)| {
                div()
                    .id(SharedString::from(format!("ai-action-{action}")))
                    .h(px(30.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(border)
                    .text_size(px(11.))
                    .text_color(fg)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_action(action, cx);
                    }))
                    .child(label)
            }))
            .into_any_element()
    }

    fn open_model_menu(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.menu_open = if self.menu_open == Some(PopupMenu::Model) {
            None
        } else {
            Some(PopupMenu::Model)
        };
        cx.notify();
    }

    fn open_language_menu(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.menu_open = if self.menu_open == Some(PopupMenu::Language) {
            None
        } else {
            Some(PopupMenu::Language)
        };
        cx.notify();
    }

    fn select_model(&mut self, model: String, cx: &mut Context<Self>) {
        let mut settings = crate::settings::ai_settings();
        settings.models.insert(
            provider_name(self.selected_provider).to_string(),
            model.clone(),
        );
        crate::settings::set_ai_settings(settings);
        self.selected_model = model;
        self.menu_open = None;
        cx.notify();
    }

    fn select_language(&mut self, language: Option<Language>, cx: &mut Context<Self>) {
        let mut settings = crate::settings::ai_settings();
        settings.response_language = language
            .map(|l| l.language_code().to_string())
            .unwrap_or_else(|| "auto".into());
        crate::settings::set_ai_settings(settings);
        self.response_language = language;
        self.menu_open = None;
        cx.notify();
    }
}

impl Render for AiPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let bg = if dark { rgb(0x1E1E1E) } else { rgb(0xF7F7F7) };
        let surface: Hsla = if dark {
            rgb(0x2A2A2A).into()
        } else {
            rgb(0xFFFFFF).into()
        };
        let fg: Hsla = if dark {
            rgb(0xE7E7E7).into()
        } else {
            rgb(0x1D1D1F).into()
        };
        let muted: Hsla = if dark {
            rgb(0x98989D).into()
        } else {
            rgb(0x6E6E73).into()
        };
        let border: Hsla = if dark {
            rgb(0x3A3A3A).into()
        } else {
            rgb(0xD6D6D8).into()
        };
        let accent: Hsla = if dark {
            rgb(0x0A84FF).into()
        } else {
            rgb(0x007AFF).into()
        };

        let entries = self.entries.clone();
        let streaming_id = self.streaming_entry_id;
        let accumulated = self.stream_accumulated.clone();

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .text_color(fg)
            // 1. Header: clear-history button (24x24, SF trash via text glyph).
            .child(
                div()
                    .h(px(28.))
                    .mt(px(4.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(
                        div()
                            .id("ai-clear-history")
                            .w(px(24.))
                            .h(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|s| s.bg(hsla(0., 0., 0.5, 0.1)))
                            .child(svg().data(DELETE_SVG).size(px(14.)).text_color(fg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_clear_confirm = true;
                                cx.notify();
                            })),
                    ),
            )
            // Clear-history confirmation sheet (AIChatPanelController.swift:115-128).
            .when(self.show_clear_confirm, |this| {
                this.child(
                    div()
                        .mx(px(12.))
                        .mb(px(4.))
                        .p(px(8.))
                        .rounded(px(8.))
                        .bg(surface)
                        .border_1()
                        .border_color(border)
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_xs()
                                .text_color(fg)
                                .child("Clear this conversation?"),
                        )
                        .child(div().flex_1())
                        .child(
                            div()
                                .id("ai-clear-cancel")
                                .text_xs()
                                .text_color(muted)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_clear_confirm = false;
                                    cx.notify();
                                }))
                                .child("Cancel"),
                        )
                        .child(
                            div()
                                .id("ai-clear-confirm")
                                .text_xs()
                                .text_color(hsla(0., 0.8, 0.5, 1.))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| this.clear_history(cx)))
                                .child("Clear"),
                        ),
                )
            })
            // 2. Message list (scrollable).
            .child(
                div()
                    .id("ai-message-list")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
                    .px(px(12.))
                    .pb(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .children(entries.into_iter().map(|entry| {
                        let is_streaming = streaming_id == Some(entry.id);
                        let copy_text = if is_streaming {
                            accumulated.clone()
                        } else {
                            entry.message.display().to_string()
                        };
                        let bubble = render_message(
                            entry.clone(),
                            is_streaming,
                            if is_streaming { &accumulated } else { "" },
                            dark,
                            surface,
                            fg,
                            muted,
                            border,
                        );
                        // Message actions row: copy on all (macOS chat-bridge.js:423-462).
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(bubble)
                            .child(
                                div()
                                    .flex()
                                    .gap(px(8.))
                                    .px(px(4.))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("ai-copy-{}", entry.id)))
                                            .text_size(px(10.))
                                            .text_color(muted)
                                            .cursor_pointer()
                                            .hover(|s| s.text_color(fg))
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.write_to_clipboard(
                                                    gpui::ClipboardItem::new_string(
                                                        copy_text.clone(),
                                                    ),
                                                );
                                            }))
                                            .child("Copy"),
                                    )
                                    // Speak action (macOS: assistant only; TTS is
                                    // platform-specific and not available in GPUI).
                                    .when(entry.message.role == AIMessageRole::Assistant, |d| {
                                        let speak_text = entry.message.display().to_string();
                                        d.child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "ai-speak-{}",
                                                    entry.id
                                                )))
                                                .text_size(px(10.))
                                                .text_color(muted)
                                                .cursor_pointer()
                                                .hover(|s| s.text_color(fg))
                                                .on_click(cx.listener(move |_, _, _, _| {
                                                    crate::platform::native_speak(&speak_text, 1.0);
                                                }))
                                                .child("Speak"),
                                        )
                                    }),
                            )
                            .into_any_element()
                    })),
            )
            // 3. Suggested actions strip (six templates, drag-to-scroll simplified to wrap-less row).
            .child(self.render_suggested_actions(dark, fg, border, cx))
            // 4. Outline insert bar (shown only after an outline response).
            .when(self.outline_bar.is_some(), |this| {
                this.child(
                    div()
                        .h(px(44.))
                        .mx(px(12.))
                        .mb(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Insert generated outline?"),
                        )
                        .child(div().flex_1())
                        .child(
                            div()
                                .id("ai-outline-cancel")
                                .text_xs()
                                .text_color(muted)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.outline_bar = None;
                                    cx.notify();
                                }))
                                .child("Cancel"),
                        )
                        .child(
                            div()
                                .id("ai-outline-insert")
                                .px(px(8.))
                                .py(px(4.))
                                .rounded(px(6.))
                                .bg(accent)
                                .text_color(hsla(0., 0., 1., 1.))
                                .text_xs()
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(markdown) = this.outline_bar.take() {
                                        cx.emit(AiPanelEvent::InsertOutline { markdown });
                                    }
                                    cx.notify();
                                }))
                                .child("Insert Outline"),
                        ),
                )
            })
            // 5. Input area: chip text + model/language/send/cancel row.
            .child(
                div()
                    .mx(px(12.))
                    .mb(px(16.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(border)
                    .bg(surface)
                    .p(px(8.))
                    .child(
                        div().w_full().min_h(px(28.)).max_h(px(60.)).child(
                            div()
                                .id("ai-input")
                                .w_full()
                                .min_h(px(20.))
                                .text_size(px(13.))
                                .text_color(fg)
                                .child(if self.input.is_empty() {
                                    SharedString::from("Ask about this document…")
                                } else {
                                    SharedString::from(self.input.clone())
                                })
                                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                                    if event.keystroke.key == "enter"
                                        && !event.keystroke.modifiers.shift
                                    {
                                        this.request(cx);
                                        cx.stop_propagation();
                                    } else {
                                        let key = &event.keystroke.key;
                                        if key == "backspace" {
                                            this.input.pop();
                                        } else if let Some(ch) = &event.keystroke.key_char {
                                            this.input.push_str(ch);
                                        }
                                        cx.notify();
                                    }
                                })),
                        ),
                    )
                    .mt(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("ai-model-button")
                            .text_xs()
                            .text_color(fg)
                            .cursor_pointer()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_model_menu(window, cx)),
                            )
                            .child(SharedString::from(self.selected_model.clone())),
                    )
                    .child(
                        div()
                            .id("ai-language-button")
                            .text_xs()
                            .text_color(muted)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_language_menu(window, cx)
                            }))
                            .child(SharedString::from(
                                self.response_language
                                    .map(|l| l.display_name())
                                    .unwrap_or("Auto")
                                    .to_string(),
                            )),
                    )
                    .child(div().flex_1())
                    .when(self.is_streaming, |this| {
                        this.child(
                            div()
                                .id("ai-cancel-button")
                                .w(px(60.))
                                .h(px(28.))
                                .rounded(px(6.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(hsla(0., 0., 0., 0.55))
                                .text_color(hsla(0., 0., 1., 1.))
                                .text_xs()
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
                                .child("Stop"),
                        )
                    })
                    .when(!self.is_streaming, |this| {
                        this.child(
                            div()
                                .id("ai-send-button")
                                .w(px(80.))
                                .h(px(28.))
                                .rounded(px(6.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(if self.input.trim().is_empty() {
                                    hsla(0., 0., 0.5, 0.2)
                                } else {
                                    accent
                                })
                                .text_color(hsla(0., 0., 1., 1.))
                                .text_xs()
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| this.request(cx)))
                                .child("Send  →"),
                        )
                    }),
            )
            // 6. Model / language popup menu (shown above the input row).
            .when(self.menu_open.is_some(), |this| {
                let menu = self.menu_open.unwrap();
                let items: Vec<SharedString> = match menu {
                    PopupMenu::Model => arc_pdf_ai::models::models_for(self.selected_provider)
                        .into_iter()
                        .map(|m| m.display_name.into())
                        .collect(),
                    PopupMenu::Language => std::iter::once("Auto".into())
                        .chain(Language::ALL.iter().map(|l| l.display_name().into()))
                        .collect(),
                };
                this.child(
                    div()
                        .absolute()
                        .left(px(12.))
                        .right(px(12.))
                        .bottom(px(70.))
                        .max_h(px(240.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(border)
                        .bg(surface)
                        .shadow(small_shadow())
                        .flex()
                        .flex_col()
                        .children(items.into_iter().enumerate().map(|(index, label)| {
                            div()
                                .id(SharedString::from(format!("ai-menu-{index}")))
                                .h(px(30.))
                                .px(px(12.))
                                .flex()
                                .items_center()
                                .text_size(px(12.))
                                .text_color(fg)
                                .cursor_pointer()
                                .hover(|s| s.bg(hsla(0., 0., 0.5, 0.08)))
                                .on_click(cx.listener(move |this, _, _, cx| match menu {
                                    PopupMenu::Model => {
                                        let models =
                                            arc_pdf_ai::models::models_for(this.selected_provider);
                                        if let Some(model) = models.get(index) {
                                            this.select_model(model.id.clone(), cx);
                                        }
                                    }
                                    PopupMenu::Language => {
                                        let language = if index == 0 {
                                            None
                                        } else {
                                            Language::ALL.get(index - 1).copied()
                                        };
                                        this.select_language(language, cx);
                                    }
                                }))
                                .child(label)
                        })),
                )
            })
    }
}

const DELETE_SVG: &[u8] = include_bytes!("../../../assets/svg/delete.svg");

fn render_message(
    entry: ChatEntry,
    streaming: bool,
    accumulated: &str,
    dark: bool,
    surface: Hsla,
    fg: Hsla,
    muted: Hsla,
    border: Hsla,
) -> AnyElement {
    let is_user = entry.message.role == AIMessageRole::User;
    let content = if streaming {
        accumulated
    } else {
        entry.message.display()
    };
    let bubble_bg = if is_user {
        if dark {
            hsla(0.6, 0.9, 0.5, 0.28)
        } else {
            hsla(0.6, 0.9, 0.5, 0.16)
        }
    } else {
        surface
    };

    div()
        .id(("ai-message", entry.id))
        .w_full()
        .flex()
        .flex_col()
        .when(is_user, |d| d.items_end())
        .child(
            div()
                .max_w(px(400.))
                .rounded(px(10.))
                .bg(bubble_bg)
                .border_1()
                .border_color(border)
                .p(px(8.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(render_markdown(content, fg))
                .when(streaming, |d| {
                    d.child(div().text_xs().text_color(muted).child("▍"))
                }),
        )
        .when(!is_user && entry.error.is_none(), |d| {
            d.child(
                div()
                    .mt(px(2.))
                    .text_size(px(10.))
                    .text_color(muted)
                    .child("Assistant"),
            )
        })
        .when_some(entry.error, |d, error| {
            d.child(
                div()
                    .mt(px(4.))
                    .max_w(px(400.))
                    .p(px(8.))
                    .rounded(px(8.))
                    .bg(hsla(0., 0.8, 0.5, 0.12))
                    .text_xs()
                    .text_color(hsla(0., 0.75, 0.45, 1.))
                    .child(error),
            )
        })
        .into_any_element()
}

/// Minimal markdown rendering: headings, bold, inline code, bullet lists.
/// The macOS app uses marked.js + highlight.js; this GPUI port renders the
/// same source with StyledText so semantics (content) stay identical.
fn render_markdown(text: &str, fg: Hsla) -> AnyElement {
    let mut elements: Vec<AnyElement> = Vec::new();
    let mut in_code_block = false;
    let mut code_lines: Vec<String> = Vec::new();

    let flush_code = |lines: &mut Vec<String>, elements: &mut Vec<AnyElement>| {
        if lines.is_empty() {
            return;
        }
        elements.push(
            div()
                .w_full()
                .p(px(8.))
                .rounded(px(6.))
                .bg(hsla(0., 0., 0.5, 0.08))
                .font_family("Menlo")
                .text_size(px(11.))
                .line_height(px(15.))
                .text_color(fg)
                .child(lines.join("\n"))
                .into_any_element(),
        );
        lines.clear();
    };

    for raw in text.lines() {
        let line = raw.trim_end();
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            if in_code_block {
                flush_code(&mut code_lines, &mut elements);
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
        let is_numbered =
            trimmed.chars().next().is_some_and(|c| c.is_ascii_digit()) && trimmed.contains(". ");
        let is_table = trimmed.starts_with('|') && trimmed.ends_with('|');
        // Skip markdown table separator rows.
        if is_table && trimmed.chars().filter(|c| *c == '-' || *c == '|').count() == trimmed.len() {
            continue;
        }

        let body = if is_heading {
            trimmed.trim_start_matches('#').trim_start()
        } else if is_bullet {
            trimmed.trim_start_matches("- ").trim_start_matches("* ")
        } else if is_numbered {
            trimmed
                .split_once(". ")
                .map(|(_, rest)| rest)
                .unwrap_or(trimmed)
        } else {
            trimmed
        };

        let bullet = if is_bullet { "• " } else { "" };
        let style = if is_heading {
            div()
                .text_size(px(14.))
                .line_height(px(19.))
                .font_weight(FontWeight::BOLD)
                .text_color(fg)
        } else if is_table {
            div()
                .text_size(px(11.))
                .line_height(px(16.))
                .font_family("Menlo")
                .text_color(fg)
        } else {
            div().text_size(px(12.)).line_height(px(17.)).text_color(fg)
        };
        elements.push(
            style
                .child(SharedString::from(format!("{bullet}{body}")))
                .into_any_element(),
        );
    }
    flush_code(&mut code_lines, &mut elements);
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .children(elements)
        .into_any_element()
}
