//! Typed errors ported from Arc-AI-Core `Models/AIError.swift:12-134`.

use thiserror::Error;

pub type Result<T> = std::result::Result<T, AIError>;

#[derive(Debug, Error)]
pub enum AIError {
    #[error("Invalid API key")]
    InvalidApiKey,
    #[error("Network error: {0}")]
    NetworkError(String),
    #[error("Invalid response from provider")]
    InvalidResponse,
    #[error("Rate limit exceeded")]
    RateLimitExceeded,
    #[error("No AI provider is configured")]
    NoProviderConfigured,
    #[error("Request cancelled")]
    RequestCancelled,
    #[error("Request timed out")]
    RequestTimeout,
    #[error("Tool execution failed: {0}")]
    ToolExecutionFailed(String),
    #[error("Tool not found: {0}")]
    ToolNotFound(String),
    #[error("Too many tool call iterations")]
    TooManyToolCalls,
    #[error("{0}")]
    ApiError(String),
}
