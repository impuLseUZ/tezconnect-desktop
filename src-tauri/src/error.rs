//! Application-wide error type.
//!
//! Every fallible operation returns [`AppResult`]. Errors cross the IPC boundary as
//! `{ code, message }` so the frontend can map `code` to a localized message.

use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("file system error: {0}")]
    Io(#[from] std::io::Error),

    #[error("stored data is malformed: {0}")]
    Json(#[from] serde_json::Error),

    /// Invalid input. `key` names a translated message in the UI (`errors.keys.<key>`);
    /// `message` is the English text for logs and as a fallback.
    #[error("{message}")]
    Validation {
        key: Option<&'static str>,
        message: String,
    },

    #[error("platform error: {0}")]
    Platform(String),

    #[error("internal error: {0}")]
    Internal(String),
}

impl AppError {
    /// Stable machine-readable code used by the frontend for localization.
    pub fn code(&self) -> &'static str {
        match self {
            AppError::Io(_) => "io",
            AppError::Json(_) => "data_format",
            AppError::Validation { .. } => "validation",
            AppError::Platform(_) => "platform",
            AppError::Internal(_) => "internal",
        }
    }

    pub fn validation(message: impl Into<String>) -> Self {
        AppError::Validation {
            key: None,
            message: message.into(),
        }
    }

    /// A validation error the UI shows in the user's language.
    pub fn invalid(key: &'static str, message: impl Into<String>) -> Self {
        AppError::Validation {
            key: Some(key),
            message: message.into(),
        }
    }
}

impl From<tauri::Error> for AppError {
    fn from(err: tauri::Error) -> Self {
        AppError::Platform(err.to_string())
    }
}

impl Serialize for AppError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let key = match self {
            AppError::Validation { key, .. } => *key,
            _ => None,
        };
        let mut s = serializer.serialize_struct("AppError", 3)?;
        s.serialize_field("code", self.code())?;
        s.serialize_field("message", &self.to_string())?;
        s.serialize_field("key", &key)?;
        s.end()
    }
}

pub type AppResult<T> = Result<T, AppError>;

#[cfg(windows)]
impl From<windows::core::Error> for AppError {
    fn from(err: windows::core::Error) -> Self {
        AppError::Platform(format!(
            "{} (HRESULT {:#010x})",
            err.message(),
            err.code().0
        ))
    }
}

/// Adds the name of the failed operation to an error, e.g. `"ProcessInput: …"`.
pub trait Context<T> {
    fn context(self, operation: &str) -> AppResult<T>;
}

impl<T, E: Into<AppError>> Context<T> for Result<T, E> {
    fn context(self, operation: &str) -> AppResult<T> {
        self.map_err(|e| match e.into() {
            AppError::Platform(m) => AppError::Platform(format!("{operation}: {m}")),
            AppError::Internal(m) => AppError::Internal(format!("{operation}: {m}")),
            other => other,
        })
    }
}
