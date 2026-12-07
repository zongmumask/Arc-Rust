//! Engine errors shared by the Rust PDFium wrapper classes.

use thiserror::Error;

#[derive(Debug, Error)]
#[error("{0}")]
pub struct EngineError(pub String);

impl EngineError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

pub type Result<T> = std::result::Result<T, EngineError>;
