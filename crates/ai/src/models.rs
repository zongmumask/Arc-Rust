//! Value types ported from Arc-AI-Core `Models/AIModels.swift`.
//! Enum serde names match the Swift rawValues exactly for history compatibility.

use serde::{Deserialize, Serialize};

/// `AIProviderType` — AIModels.swift:13-38
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AIProviderType {
    Openai,
    Anthropic,
    Google,
    Deepseek,
    Glm,
    Grok,
}

impl AIProviderType {
    pub const ALL: [Self; 6] = [
        Self::Openai,
        Self::Anthropic,
        Self::Google,
        Self::Deepseek,
        Self::Glm,
        Self::Grok,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Openai => "OpenAI",
            Self::Anthropic => "Anthropic",
            Self::Google => "Google",
            Self::Deepseek => "DeepSeek",
            Self::Glm => "GLM",
            Self::Grok => "Grok",
        }
    }

    pub fn default_endpoint(self) -> &'static str {
        match self {
            Self::Openai => "https://api.openai.com/v1/chat/completions",
            Self::Anthropic => "https://api.anthropic.com/v1/messages",
            Self::Google => "https://generativelanguage.googleapis.com/v1beta/interactions",
            Self::Deepseek => "https://api.deepseek.com/chat/completions",
            Self::Glm => "https://open.bigmodel.cn/api/paas/v4/chat/completions",
            Self::Grok => "https://api.x.ai/v1/chat/completions",
        }
    }

    pub fn max_tokens(self) -> u32 {
        match self {
            Self::Google | Self::Deepseek => 8192,
            _ => 4096,
        }
    }

    /// `supportsVision` in Swift — the `render_page` tool is withheld when false.
    pub fn supports_vision(self) -> bool {
        matches!(
            self,
            Self::Openai | Self::Anthropic | Self::Google | Self::Grok
        )
    }
}

/// `AIMessageRole` — AIModels.swift:43-48
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AIMessageRole {
    System,
    User,
    Assistant,
    Tool,
}

/// `AIResponseType` — AIModels.swift:124-146
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AIResponseType {
    Chat,
    Mindmap,
    Diagram,
    Table,
    Outline,
}

impl AIResponseType {
    pub fn js_content_type(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Mindmap => "mindmap",
            Self::Diagram => "diagram",
            Self::Table => "table",
            Self::Outline => "outline",
        }
    }

    pub fn loading_label(self) -> &'static str {
        match self {
            Self::Chat => "Thinking...",
            Self::Mindmap => "Generating mind map...",
            Self::Diagram => "Generating diagram...",
            Self::Table => "Extracting table...",
            Self::Outline => "Generating outline...",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagramType {
    Mindmap,
    Mermaid,
}

/// `AIMessage` — AIModels.swift:53-109. `displayText` is the short bubble text;
/// `content` is the full prompt text sent to the model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AIMessage {
    pub role: AIMessageRole,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_text: Option<String>,
    /// Unix milliseconds. Swift uses Date; JSON history stores a number here.
    pub timestamp: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_base64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_mime_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<AIResponseType>,
}

impl AIMessage {
    pub fn new(role: AIMessageRole, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            display_text: None,
            timestamp: now_millis(),
            tool_calls: None,
            tool_call_id: None,
            tool_name: None,
            image_base64: None,
            image_mime_type: None,
            content_type: None,
        }
    }

    pub fn display(&self) -> &str {
        self.display_text.as_deref().unwrap_or(&self.content)
    }
}

/// `AIResponse` — AIModels.swift:151-191
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AIResponse {
    pub content: String,
    pub provider: AIProviderType,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_used: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<AIResponseType>,
}

/// `PDFContext` — AIModels.swift:196-220. `page_number` is 1-based.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PDFContext {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_number: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_string: Option<String>,
}

/// `Language` — AIModels.swift:225-291. rawValue is the language code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Language {
    #[serde(rename = "zh-Hans")]
    ChineseSimplified,
    #[serde(rename = "zh-Hant")]
    ChineseTraditional,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "ja")]
    Japanese,
    #[serde(rename = "fr")]
    French,
    #[serde(rename = "de")]
    German,
    #[serde(rename = "es")]
    Spanish,
    #[serde(rename = "pt")]
    Portuguese,
    #[serde(rename = "it")]
    Italian,
    #[serde(rename = "ko")]
    Korean,
    #[serde(rename = "ru")]
    Russian,
    #[serde(rename = "ar")]
    Arabic,
}

impl Language {
    pub const ALL: [Self; 12] = [
        Self::ChineseSimplified,
        Self::ChineseTraditional,
        Self::English,
        Self::Japanese,
        Self::French,
        Self::German,
        Self::Spanish,
        Self::Portuguese,
        Self::Italian,
        Self::Korean,
        Self::Russian,
        Self::Arabic,
    ];

    pub fn language_code(self) -> &'static str {
        match self {
            Self::ChineseSimplified => "zh-Hans",
            Self::ChineseTraditional => "zh-Hant",
            Self::English => "en",
            Self::Japanese => "ja",
            Self::French => "fr",
            Self::German => "de",
            Self::Spanish => "es",
            Self::Portuguese => "pt",
            Self::Italian => "it",
            Self::Korean => "ko",
            Self::Russian => "ru",
            Self::Arabic => "ar",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::ChineseSimplified => "简体中文",
            Self::ChineseTraditional => "繁體中文",
            Self::English => "English",
            Self::Japanese => "日本語",
            Self::French => "Français",
            Self::German => "Deutsch",
            Self::Spanish => "Español",
            Self::Portuguese => "Português",
            Self::Italian => "Italiano",
            Self::Korean => "한국어",
            Self::Russian => "Русский",
            Self::Arabic => "العربية",
        }
    }
}

/// `AIModelDefinition` — AIModels.swift:296-302
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AIModelDefinition {
    pub id: String,
    pub display_name: String,
}

fn models(ids: &[(&str, &str)]) -> Vec<AIModelDefinition> {
    ids.iter()
        .map(|(id, name)| AIModelDefinition {
            id: (*id).to_string(),
            display_name: (*name).to_string(),
        })
        .collect()
}

/// `AIProviderModels` — AIModels.swift:307-389 (exact IDs preserved).
pub fn models_for(provider: AIProviderType) -> Vec<AIModelDefinition> {
    match provider {
        AIProviderType::Anthropic => models(&[
            ("claude-opus-5", "Claude Opus 5"),
            ("claude-sonnet-5", "Claude Sonnet 5"),
            ("claude-fable-5-1", "Claude Fable 5.1"),
            ("claude-haiku-4-5-20251001", "Claude Haiku 4.5"),
        ]),
        AIProviderType::Openai => models(&[
            ("gpt-5.2", "GPT-5.2"),
            ("gpt-5.1", "GPT-5.1"),
            ("gpt-5", "GPT-5"),
            ("gpt-5-mini", "GPT-5 Mini"),
            ("gpt-5-nano", "GPT-5 Nano"),
            ("gpt-4o", "GPT-4o"),
            ("gpt-4o-mini", "GPT-4o Mini"),
            ("o3", "o3"),
            ("o4-mini", "o4-mini"),
        ]),
        AIProviderType::Google => models(&[
            ("gemini-3.6-flash", "Gemini 3.6 Flash"),
            ("gemini-3.8-flash", "Gemini 3.8 Flash"),
            ("gemini-3.5-flash-lite", "Gemini 3.5 Flash Lite"),
        ]),
        AIProviderType::Deepseek => models(&[
            ("deepseek-flash", "DeepSeek Flash"),
            ("deepseek-v4-pro", "DeepSeek V4 Pro"),
        ]),
        AIProviderType::Glm => models(&[
            ("glm-4.6", "GLM-4.6"),
            ("glm-4.5", "GLM-4.5"),
            ("glm-4.5-air", "GLM-4.5 Air"),
            ("glm-4.5-flash", "GLM-4.5 Flash"),
        ]),
        AIProviderType::Grok => models(&[
            ("grok-4.6", "Grok 4.6"),
            ("grok-4.5", "Grok 4.5"),
            ("grok-4.3", "Grok 4.3"),
        ]),
    }
}

pub fn default_models(provider: AIProviderType) -> Vec<String> {
    models_for(provider)
        .into_iter()
        .take(2)
        .map(|m| m.id)
        .collect()
}

/// `ProcessAction` — AIDocumentProcessor.swift:14-27
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProcessAction {
    Summarize,
    Translate,
    Outline,
}

pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_raw_values_match_swift() {
        assert_eq!(
            serde_json::to_string(&AIProviderType::Openai).unwrap(),
            "\"openai\""
        );
        assert_eq!(
            serde_json::to_string(&AIProviderType::Anthropic).unwrap(),
            "\"anthropic\""
        );
        assert_eq!(
            serde_json::to_string(&AIProviderType::Glm).unwrap(),
            "\"glm\""
        );
        assert_eq!(
            serde_json::to_string(&AIResponseType::Mindmap).unwrap(),
            "\"mindmap\""
        );
        assert_eq!(
            serde_json::to_string(&Language::ChineseSimplified).unwrap(),
            "\"zh-Hans\""
        );
        assert_eq!(
            serde_json::to_string(&AIMessageRole::Tool).unwrap(),
            "\"tool\""
        );
    }

    #[test]
    fn default_models_are_first_two() {
        assert_eq!(
            default_models(AIProviderType::Openai),
            vec!["gpt-5.2", "gpt-5.1"]
        );
    }
}
