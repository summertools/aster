//! Error types shared by the library, CLI, and terminal UI.

use thiserror::Error;

/// Convenience result used throughout Aster.
pub type Result<T> = std::result::Result<T, AsterError>;

/// A user-facing error. Messages are safe to print after sanitisation.
#[derive(Debug, Error)]
pub enum AsterError {
    #[error("{0}")]
    Message(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("configuration error: {0}")]
    Config(String),
    #[error("API error: {0}")]
    Api(String),
    #[error("cancelled")]
    Cancelled,
}

impl AsterError {
    pub fn msg(message: impl Into<String>) -> Self {
        Self::Message(message.into())
    }

    pub fn config(message: impl Into<String>) -> Self {
        Self::Config(message.into())
    }

    pub fn api(message: impl Into<String>) -> Self {
        Self::Api(message.into())
    }
}

impl From<serde_json::Error> for AsterError {
    fn from(error: serde_json::Error) -> Self {
        Self::Message(format!("invalid JSON: {error}"))
    }
}
