//! Read-only AI tools, ported from Arc-AI-Core `Tools/`.
//! The model may only read/understand the document; the sole side-effect tool
//! is `go_to_page` (NavigationTools.swift:10-34). Write tools are deliberately
//! absent from the registry, matching AIToolExecutionService.swift:297-311.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::{AIError, Result};

/// `AIToolDefinition` — AIToolModels.swift:13-...
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AIToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

/// `AIToolCall` — AIToolModels.swift
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AIToolCall {
    pub id: String,
    pub name: String,
    pub arguments: serde_json::Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AIToolResult {
    pub tool_call_id: String,
    pub content: String,
}

/// A read-only tool the model can call. The PDF side is supplied by the host
/// through `ToolContext` so this crate stays PDFium-free.
#[async_trait]
pub trait AITool: Send + Sync {
    fn definition(&self) -> AIToolDefinition;
    async fn execute(&self, arguments: &serde_json::Value, context: &ToolContext)
        -> Result<String>;
}

/// Host-provided document seam. Mirrors `PDFDocumentContext` protocol.
pub struct ToolContext {
    pub title: String,
    pub page_count: usize,
    pub file_path: String,
    pub supports_vision: bool,
    /// Implementing these is supplied by the host (arc-pdf-shell) via closures.
    pub page_text: PageTextFn,
    pub search: SearchFn,
    pub list_annotations: ListAnnotationsFn,
    pub get_bookmarks: GetBookmarksFn,
    pub navigate: NavigateFn,
    pub render_page: RenderPageFn,
    pub process_document: ProcessDocumentFn,
}

type PageTextFn = Box<dyn Fn(usize, usize) -> Result<String> + Send + Sync>;
type SearchFn = Box<dyn Fn(&str) -> Result<String> + Send + Sync>;
type ListAnnotationsFn = Box<dyn Fn(usize) -> Result<String> + Send + Sync>;
type GetBookmarksFn = Box<dyn Fn() -> Result<String> + Send + Sync>;
type NavigateFn = Box<dyn Fn(usize) -> Result<()> + Send + Sync>;
type RenderPageFn = Box<dyn Fn(usize, f32) -> Result<String> + Send + Sync>;
type ProcessDocumentFn = Box<dyn Fn(&str, &str, Option<&str>) -> Result<String> + Send + Sync>;

macro_rules! arg {
    ($args:expr, $key:expr, $default:expr) => {
        $args
            .get($key)
            .and_then(|v| v.as_str())
            .unwrap_or($default)
            .to_string()
    };
}

macro_rules! arg_usize {
    ($args:expr, $key:expr, $default:expr) => {
        $args.get($key).and_then(|v| v.as_u64()).unwrap_or($default) as usize
    };
}

// --- get_document_info (DocumentTools.swift:10-25) ---
pub struct GetDocumentInfo;
#[async_trait]
impl AITool for GetDocumentInfo {
    fn definition(&self) -> AIToolDefinition {
        AIToolDefinition {
            name: "get_document_info".into(),
            description: "Get the document title, page count and file path".into(),
            parameters: serde_json::json!({"type": "object", "properties": {}}),
        }
    }
    async fn execute(&self, _: &serde_json::Value, ctx: &ToolContext) -> Result<String> {
        Ok(format!(
            "Title: {}\nPages: {}\nPath: {}",
            ctx.title, ctx.page_count, ctx.file_path
        ))
    }
}

// --- get_page_text (TextTools.swift:10-37) ---
pub struct GetPageText;
#[async_trait]
impl AITool for GetPageText {
    fn definition(&self) -> AIToolDefinition {
        AIToolDefinition {
            name: "get_page_text".into(),
            description: "Get the text layer of a page (1-based)".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "page": {"type": "integer", "description": "1-based page number"},
                    "max_length": {"type": "integer", "description": "Max characters (default 2000)"}
                },
                "required": ["page"]
            }),
        }
    }
    async fn execute(&self, args: &serde_json::Value, ctx: &ToolContext) -> Result<String> {
        let page = arg_usize!(args, "page", 1);
        let max_length = arg_usize!(args, "max_length", 2000);
        if page == 0 || page > ctx.page_count {
            return Err(AIError::ToolExecutionFailed(format!(
                "Page {page} out of range"
            )));
        }
        let text = (ctx.page_text)(page, max_length)?;
        Ok(if text.len() >= max_length {
            format!("{text}\n[Text truncated. This page may be scanned — try render_page.]")
        } else {
            text
        })
    }
}

// --- search_text (TextTools.swift:41-76) ---
pub struct SearchText;
#[async_trait]
impl AITool for SearchText {
    fn definition(&self) -> AIToolDefinition {
        AIToolDefinition {
            name: "search_text".into(),
            description: "Search text across the document, returning per-page excerpts".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "query": {"type": "string"},
                    "case_sensitive": {"type": "boolean", "description": "Default false"}
                },
                "required": ["query"]
            }),
        }
    }
    async fn execute(&self, args: &serde_json::Value, ctx: &ToolContext) -> Result<String> {
        let query = arg!(args, "query", "");
        if query.is_empty() {
            return Err(AIError::ToolExecutionFailed("Empty query".into()));
        }
        (ctx.search)(&query)
    }
}

// --- list_annotations (AnnotationTools.swift:10-47) ---
pub struct ListAnnotations;
#[async_trait]
impl AITool for ListAnnotations {
    fn definition(&self) -> AIToolDefinition {
        AIToolDefinition {
            name: "list_annotations".into(),
            description: "List annotations on a page (subtype, contents, rect)".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {"page": {"type": "integer"}},
                "required": ["page"]
            }),
        }
    }
    async fn execute(&self, args: &serde_json::Value, ctx: &ToolContext) -> Result<String> {
        let page = arg_usize!(args, "page", 1);
        (ctx.list_annotations)(page)
    }
}

// --- go_to_page (NavigationTools.swift:10-34): the ONLY side-effecting tool ---
pub struct GoToPage;
#[async_trait]
impl AITool for GoToPage {
    fn definition(&self) -> AIToolDefinition {
        AIToolDefinition {
            name: "go_to_page".into(),
            description: "Navigate the viewer to a page (1-based)".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {"page": {"type": "integer"}},
                "required": ["page"]
            }),
        }
    }
    async fn execute(&self, args: &serde_json::Value, ctx: &ToolContext) -> Result<String> {
        let page = arg_usize!(args, "page", 1);
        if page == 0 || page > ctx.page_count {
            return Err(AIError::ToolExecutionFailed(format!(
                "Page {page} out of range"
            )));
        }
        (ctx.navigate)(page)?;
        Ok(format!("Navigated to page {page}"))
    }
}

// --- render_page (RenderTools.swift:12-47): vision-only ---
pub struct RenderPage;
#[async_trait]
impl AITool for RenderPage {
    fn definition(&self) -> AIToolDefinition {
        AIToolDefinition {
            name: "render_page".into(),
            description: "Render a page as a PNG image (base64) for visual inspection".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "page": {"type": "integer"},
                    "scale": {"type": "number", "description": "Default 2.0"}
                },
                "required": ["page"]
            }),
        }
    }
    async fn execute(&self, args: &serde_json::Value, ctx: &ToolContext) -> Result<String> {
        if !ctx.supports_vision {
            return Err(AIError::ToolNotFound(
                "render_page (provider has no vision support)".into(),
            ));
        }
        let page = arg_usize!(args, "page", 1);
        let scale = args.get("scale").and_then(|v| v.as_f64()).unwrap_or(2.0) as f32;
        (ctx.render_page)(page, scale)
    }
}

// --- get_bookmarks (BookmarkTools.swift:92-132) ---
pub struct GetBookmarks;
#[async_trait]
impl AITool for GetBookmarks {
    fn definition(&self) -> AIToolDefinition {
        AIToolDefinition {
            name: "get_bookmarks".into(),
            description: "Get the document bookmark tree".into(),
            parameters: serde_json::json!({"type": "object", "properties": {}}),
        }
    }
    async fn execute(&self, _: &serde_json::Value, ctx: &ToolContext) -> Result<String> {
        (ctx.get_bookmarks)()
    }
}

// --- process_document (DocumentProcessingTool.swift:24-180) ---
pub struct ProcessDocument;
#[async_trait]
impl AITool for ProcessDocument {
    fn definition(&self) -> AIToolDefinition {
        AIToolDefinition {
            name: "process_document".into(),
            description: "Map-Reduce over a page range: summarize, translate or outline".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["summarize", "translate", "outline"]},
                    "page_range": {"type": "string", "description": "all, N-M, or a,b-c"},
                    "language": {"type": "string"}
                },
                "required": ["action", "page_range"]
            }),
        }
    }
    async fn execute(&self, args: &serde_json::Value, ctx: &ToolContext) -> Result<String> {
        let action = arg!(args, "action", "summarize");
        let range = arg!(args, "page_range", "all");
        let language = args.get("language").and_then(|v| v.as_str());
        (ctx.process_document)(&action, &range, language)
    }
}

/// The read-only registry — exactly the eight tools above. Write tools
/// (`create_bookmarks`, annotation editing, page manipulation) are intentionally
/// NOT registered; bookmark insertion is a user-confirmed UI action.
pub fn read_only_tools() -> Vec<Box<dyn AITool>> {
    vec![
        Box::new(GetDocumentInfo),
        Box::new(GetPageText),
        Box::new(SearchText),
        Box::new(ListAnnotations),
        Box::new(GoToPage),
        Box::new(RenderPage),
        Box::new(GetBookmarks),
        Box::new(ProcessDocument),
    ]
}

/// Tool-loop constants from AIToolExecutionService.swift:30-37.
pub const MAX_ITERATIONS: usize = 100;
pub const TOKEN_BUDGET: usize = 50_000;
pub const CONVERGENCE_CHARS: usize = 60;

/// Compress a tool result to head 2000 + tail 1000 when longer than 3000 chars
/// (AIToolExecutionService.swift:321-334).
pub fn compress_tool_result(text: &str) -> String {
    if text.chars().count() <= 3000 {
        return text.to_string();
    }
    let head: String = text.chars().take(2000).collect();
    let tail: String = text
        .chars()
        .rev()
        .take(1000)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("{head}\n…[truncated]…\n{tail}")
}
