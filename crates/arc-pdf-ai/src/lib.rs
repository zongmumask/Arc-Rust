//! AI core: provider-agnostic models, protocols, streaming and tools.
//! Ported from Arc-macOS `Arc-AI-Core` with semantics preserved.

pub mod models;
pub mod error;
pub mod prompt;
pub mod provider;
pub mod service;
pub mod history;
pub mod tools;
pub mod processor;

pub use error::{AIError, Result};
pub use history::{ChatHistoryFile, ChatHistoryStore};
pub use models::*;
pub use prompt::*;
pub use provider::*;
pub use service::AIService;
pub use tools::*;
