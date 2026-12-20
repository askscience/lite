//! LiteAura's plugin error type without the HTTP server: the same variants for
//! the errors a core returns, shown as text.

use std::fmt;

/// LiteAura translated user-facing messages on its server; a Lite app shows them
/// through its own catalogs, so this is the identity.
pub fn translate(message: impl Into<String>) -> String {
    message.into()
}

#[derive(Debug)]
pub enum AppError {
    NotFound(String),
    Unauthorized(String),
    BadRequest(String),
    Internal(String),
    /// An HTTP client error: reqwest's with the `http` feature, else its text.
    Http(HttpError),
}

#[cfg(feature = "http")]
pub type HttpError = reqwest::Error;
#[cfg(not(feature = "http"))]
pub type HttpError = String;

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        AppError::Internal(format!("IO error: {}", e))
    }
}

impl From<serde_json::Error> for AppError {
    fn from(e: serde_json::Error) -> Self {
        AppError::Internal(format!("JSON error: {}", e))
    }
}

#[cfg(feature = "http")]
impl From<reqwest::Error> for AppError {
    fn from(e: reqwest::Error) -> Self {
        AppError::Http(e)
    }
}

impl std::error::Error for AppError {}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppError::NotFound(msg) => write!(f, "Not found: {}", msg),
            AppError::Unauthorized(msg) => write!(f, "Unauthorized: {}", msg),
            AppError::BadRequest(msg) => write!(f, "Bad request: {}", msg),
            AppError::Internal(msg) => write!(f, "Internal error: {}", msg),
            AppError::Http(msg) => write!(f, "HTTP error: {}", msg),
        }
    }
}
