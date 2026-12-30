// Rust guideline compliant 2026-12-30
//! Typed Office tool failures (dsh `tool-document/src/error.ts` 1:1).

use serde_json::{Value, json};

/// Every Office tool failure code (dsh `OFFICE_TOOL_ERROR_CODES`).
pub const OFFICE_TOOL_ERROR_CODES: &[&str] = &[
    "OFFICE_UNAVAILABLE",
    "OFFICE_BUSY",
    "OFFICE_INPUT_TOO_LARGE",
    "OFFICE_OUTPUT_TOO_LARGE",
    "OFFICE_INVALID_DOCUMENT",
    "OFFICE_UNSUPPORTED_FORMAT",
    "OFFICE_INVALID_REQUEST",
    "OFFICE_INVALID_OUTPUT",
    "OFFICE_TIMEOUT",
    "OFFICE_SOURCE_CHANGED",
    "OFFICE_CONVERSION_FAILED",
    "OFFICE_UNSUPPORTED_REMOTE_WORKSPACE",
    "MODEL_DOES_NOT_SUPPORT_IMAGES",
];

/// The tool failure code for one Office service failure code.
#[must_use]
pub fn office_kit_failure_code(code: &str) -> &'static str {
    match code {
        "unavailable" => "OFFICE_UNAVAILABLE",
        "busy" => "OFFICE_BUSY",
        "input-too-large" => "OFFICE_INPUT_TOO_LARGE",
        "output-too-large" => "OFFICE_OUTPUT_TOO_LARGE",
        "invalid-document" => "OFFICE_INVALID_DOCUMENT",
        "unsupported-format" => "OFFICE_UNSUPPORTED_FORMAT",
        "invalid-request" => "OFFICE_INVALID_REQUEST",
        "invalid-output" => "OFFICE_INVALID_OUTPUT",
        "timeout" => "OFFICE_TIMEOUT",
        "source-changed" => "OFFICE_SOURCE_CHANGED",
        _ => "OFFICE_CONVERSION_FAILED",
    }
}

/// One tool body failure (the fr-tools wire body error).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyError {
    /// Error class name (`OfficeToolError`, `ToolArgsError`, `FsError`, ...).
    pub name: String,
    /// Stable failure code.
    pub code: Option<String>,
    /// Model-facing message.
    pub message: String,
}

impl BodyError {
    /// Builds one error with an explicit name and code.
    #[must_use]
    pub fn coded(name: &str, code: &str, message: impl Into<String>) -> Self {
        Self {
            name: name.to_owned(),
            code: Some(code.to_owned()),
            message: message.into(),
        }
    }

    /// Builds one `OfficeToolError`.
    #[must_use]
    pub fn office(code: &str, message: impl Into<String>) -> Self {
        Self::coded("OfficeToolError", code, message)
    }

    /// Builds one `ToolArgsError` (`INVALID_ARGS`) with the dsh
    /// `invalid arguments: ` prefix.
    #[must_use]
    pub fn tool_args(violations: &[String]) -> Self {
        Self::coded(
            "ToolArgsError",
            "INVALID_ARGS",
            format!("invalid arguments: {}", violations.join("; ")),
        )
    }

    /// Builds one `ToolContextUnavailableError` (`TOOL_CONTEXT_UNAVAILABLE`).
    #[must_use]
    pub fn context_unavailable(message: impl Into<String>) -> Self {
        Self::coded(
            "ToolContextUnavailableError",
            "TOOL_CONTEXT_UNAVAILABLE",
            message,
        )
    }

    /// Builds one `FsError`.
    #[must_use]
    pub fn fs(code: &str, message: impl Into<String>) -> Self {
        Self::coded("FsError", code, message)
    }

    /// Builds one `AttachmentError`.
    #[must_use]
    pub fn attachment(code: &str, message: impl Into<String>) -> Self {
        Self::coded("AttachmentError", code, message)
    }

    /// Encodes the wire body error envelope (`{"error": {...}}`).
    #[must_use]
    pub fn envelope(&self) -> Value {
        let mut error = serde_json::Map::new();
        error.insert("name".to_owned(), json!(self.name));
        error.insert("message".to_owned(), json!(self.message));
        if let Some(code) = &self.code {
            error.insert("code".to_owned(), json!(code));
        }
        json!({ "error": Value::Object(error) })
    }
}
