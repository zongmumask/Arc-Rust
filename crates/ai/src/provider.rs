//! Provider protocols and SSE streaming, ported from Arc-AI-Core `Providers/`.
//! OpenAI/Anthropic/Google stream shapes are preserved; Google uses the
//! Interactions API with `step.*` events.

use futures::StreamExt;
use serde::Serialize;

use crate::error::{AIError, Result};
use crate::models::{AIMessage, AIProviderType, AIResponse};

/// Provider wire protocol family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    /// OpenAI / DeepSeek / GLM / Grok / custom OpenAI-compatible: `data: {...}` SSE.
    OpenAi,
    /// Anthropic / custom Claude-compatible: SSE events with `content_block_delta`.
    Anthropic,
    /// Google Interactions API: `step.start` / `step.delta` / `interaction.completed`.
    Google,
}

impl Protocol {
    pub fn for_provider(provider: AIProviderType) -> Self {
        match provider {
            AIProviderType::Anthropic => Self::Anthropic,
            AIProviderType::Google => Self::Google,
            _ => Self::OpenAi,
        }
    }
}

/// Provider configuration used to issue a request.
#[derive(Clone, Debug)]
pub struct ProviderConfig {
    pub provider: AIProviderType,
    pub endpoint: String,
    pub api_key: String,
    pub model: String,
    pub temperature: f32,
    pub max_tokens: u32,
}

impl ProviderConfig {
    pub fn new(provider: AIProviderType, api_key: String, model: String) -> Self {
        Self {
            provider,
            endpoint: provider.default_endpoint().into(),
            api_key,
            model,
            temperature: 0.7,
            max_tokens: provider.max_tokens(),
        }
    }
}

/// A streamed chunk: accumulated full text (Swift `onChunk` passes cumulative
/// text, not a delta — AIChatPanelController.swift:1047-1058).
#[derive(Clone, Debug)]
pub struct StreamEvent {
    pub accumulated: String,
}

/// JSON body for OpenAI-compatible chat completions.
#[derive(Clone, Debug, Serialize)]
struct OpenAiBody<'a> {
    model: &'a str,
    messages: &'a [AIMessage],
    stream: bool,
    temperature: f32,
    max_tokens: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<serde_json::Value>,
}

#[derive(Clone, Debug, Serialize)]
struct AnthropicBody<'a> {
    model: &'a str,
    messages: &'a [AIMessage],
    system: String,
    stream: bool,
    max_tokens: u32,
    temperature: f32,
}

#[derive(Clone, Debug, Serialize)]
struct GoogleBody<'a> {
    model: &'a str,
    input: String,
    stream: bool,
}

fn error_for_status(status: reqwest::StatusCode) -> AIError {
    match status.as_u16() {
        401 => AIError::InvalidApiKey,
        429 => AIError::RateLimitExceeded,
        408 | 504 => AIError::RequestTimeout,
        other => AIError::ApiError(format!("HTTP {other}")),
    }
}

fn auth_header(config: &ProviderConfig) -> (&'static str, String) {
    match config.provider {
        AIProviderType::Anthropic => ("x-api-key", config.api_key.clone()),
        AIProviderType::Google => ("x-goog-api-key", config.api_key.clone()),
        _ => ("authorization", format!("Bearer {}", config.api_key)),
    }
}

/// Build the HTTP client once per request; reqwest is cloned cheaply internally.
fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .build()
        .map_err(|e| AIError::NetworkError(e.to_string()))
}

/// Send a streaming request. `on_chunk` receives the **accumulated full text**
/// on every event; callers must replace (not append) their bubble content.
pub async fn send_message_stream<F>(
    config: &ProviderConfig,
    messages: &[AIMessage],
    mut on_chunk: F,
) -> Result<AIResponse>
where
    F: FnMut(StreamEvent) + Send,
{
    let protocol = Protocol::for_provider(config.provider);
    let http = client()?;
    let (header_name, header_value) = auth_header(config);

    let url_with_stream = if protocol == Protocol::Google {
        format!("{}?alt=sse", config.endpoint)
    } else {
        config.endpoint.clone()
    };
    let mut request = http
        .post(&url_with_stream)
        .header(header_name, header_value)
        .header("content-type", "application/json");
    if config.provider == AIProviderType::Anthropic {
        request = request.header("anthropic-version", "2023-06-01");
    }

    let body = match protocol {
        Protocol::OpenAi => {
            let system = messages
                .iter()
                .filter(|m| m.role == crate::models::AIMessageRole::System)
                .map(|m| m.content.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let mut converted: Vec<AIMessage> = messages
                .iter()
                .filter(|m| m.role != crate::models::AIMessageRole::System)
                .cloned()
                .collect();
            if !system.is_empty() {
                converted.insert(
                    0,
                    AIMessage::new(crate::models::AIMessageRole::System, system),
                );
            }
            serde_json::to_value(OpenAiBody {
                model: &config.model,
                messages: &converted,
                stream: true,
                temperature: config.temperature,
                max_tokens: config.max_tokens,
                tools: Vec::new(),
            })
        }
        Protocol::Anthropic => {
            let system = messages
                .iter()
                .filter(|m| m.role == crate::models::AIMessageRole::System)
                .map(|m| m.content.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let converted: Vec<AIMessage> = messages
                .iter()
                .filter(|m| m.role != crate::models::AIMessageRole::System)
                .cloned()
                .collect();
            serde_json::to_value(AnthropicBody {
                model: &config.model,
                messages: &converted,
                system,
                stream: true,
                max_tokens: config.max_tokens,
                temperature: config.temperature,
            })
        }
        Protocol::Google => {
            // Google Interactions API takes a flat `input` string; the service
            // layer builds the full prompt before calling this function.
            let input = messages
                .iter()
                .map(|m| format!("{}: {}", role_label(m.role), m.content))
                .collect::<Vec<_>>()
                .join("\n\n");
            serde_json::to_value(GoogleBody {
                model: &config.model,
                input,
                stream: true,
            })
        }
    }
    .map_err(|_| AIError::InvalidResponse)?;

    let response = request
        .json(&body)
        .send()
        .await
        .map_err(|e| map_reqwest_error(&e))?;

    if !response.status().is_success() {
        return Err(error_for_status(response.status()));
    }

    let mut stream = response.bytes_stream();
    let mut accumulated = String::new();
    let mut tool_calls: Option<serde_json::Value> = None;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| AIError::NetworkError(e.to_string()))?;
        let text = String::from_utf8_lossy(&chunk);
        for line in text.lines() {
            let payload = line.strip_prefix("data: ").unwrap_or(line).trim();
            if payload.is_empty() || payload == "[DONE]" {
                continue;
            }
            let Ok(json) = serde_json::from_str::<serde_json::Value>(payload) else {
                continue;
            };
            if let Some(delta) = extract_delta(protocol, &json) {
                if !delta.is_empty() {
                    accumulated.push_str(&delta);
                    on_chunk(StreamEvent {
                        accumulated: accumulated.clone(),
                    });
                }
            }
            // Accumulate tool-call fragments by index (OpenAIProvider.swift
            // ToolCallAccumulator): delta.tool_calls[i].function.arguments/id/name.
            if protocol == Protocol::OpenAi {
                if let Some(calls) = json
                    .get("choices")
                    .and_then(|c| c.get(0))
                    .and_then(|c| c.get("delta"))
                    .and_then(|d| d.get("tool_calls"))
                    .and_then(|v| v.as_array())
                {
                    let mut acc = tool_calls
                        .take()
                        .and_then(|v| v.as_array().cloned())
                        .unwrap_or_default();
                    for call in calls {
                        let index =
                            call.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                        while acc.len() <= index {
                            acc.push(serde_json::json!({"id": "", "name": "", "arguments": ""}));
                        }
                        if let Some(id) = call.get("id").and_then(|v| v.as_str()) {
                            acc[index]["id"] = serde_json::Value::String(id.to_string());
                        }
                        if let Some(function) = call.get("function") {
                            if let Some(name) = function.get("name").and_then(|v| v.as_str()) {
                                acc[index]["name"] = serde_json::Value::String(name.to_string());
                            }
                            if let Some(args) = function.get("arguments").and_then(|v| v.as_str()) {
                                let cur =
                                    acc[index]["arguments"].as_str().unwrap_or("").to_string();
                                acc[index]["arguments"] = serde_json::Value::String(cur + args);
                            }
                        }
                    }
                    tool_calls = serde_json::Value::Array(acc).into();
                }
            }
        }
    }

    Ok(AIResponse {
        content: accumulated,
        provider: config.provider,
        model: config.model.clone(),
        tokens_used: None,
        finish_reason: None,
        tool_calls,
        content_type: None,
    })
}

fn role_label(role: crate::models::AIMessageRole) -> &'static str {
    match role {
        crate::models::AIMessageRole::System => "System",
        crate::models::AIMessageRole::User => "User",
        crate::models::AIMessageRole::Assistant => "Assistant",
        crate::models::AIMessageRole::Tool => "Tool",
    }
}

/// Extracts a text delta from one SSE payload, per protocol.
fn extract_delta(protocol: Protocol, json: &serde_json::Value) -> Option<String> {
    match protocol {
        Protocol::OpenAi => json
            .get("choices")?
            .get(0)?
            .get("delta")?
            .get("content")?
            .as_str()
            .map(|s| s.to_string()),
        Protocol::Anthropic => {
            if json.get("type").and_then(|t| t.as_str()) != Some("content_block_delta") {
                return None;
            }
            json.get("delta")?
                .get("text")?
                .as_str()
                .map(|s| s.to_string())
        }
        Protocol::Google => {
            let event_type = json.get("type").and_then(|t| t.as_str()).unwrap_or("");
            if event_type == "step.delta" || event_type == "interaction.completed" {
                json.get("delta")
                    .or_else(|| json.get("content"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            } else {
                None
            }
        }
    }
}

fn map_reqwest_error(error: &reqwest::Error) -> AIError {
    if error.is_timeout() {
        AIError::RequestTimeout
    } else {
        AIError::NetworkError(error.to_string())
    }
}

/// Validate an API key with the provider's models endpoint.
pub async fn validate_api_key(config: &ProviderConfig) -> Result<bool> {
    let http = client()?;
    let (header_name, header_value) = auth_header(config);
    let url = match config.provider {
        AIProviderType::Openai => "https://api.openai.com/v1/models",
        AIProviderType::Anthropic => "https://api.anthropic.com/v1/models",
        AIProviderType::Google => "https://generativelanguage.googleapis.com/v1beta/models",
        AIProviderType::Deepseek => "https://api.deepseek.com/models",
        AIProviderType::Glm => "https://open.bigmodel.cn/api/paas/v4/models",
        AIProviderType::Grok => "https://api.x.ai/v1/models",
    };
    let response = http
        .get(url)
        .header(header_name, header_value)
        .send()
        .await
        .map_err(|e| map_reqwest_error(&e))?;
    match response.status().as_u16() {
        200..=299 => Ok(true),
        401 | 403 => Ok(false),
        other => Err(AIError::ApiError(format!("HTTP {other}"))),
    }
}
