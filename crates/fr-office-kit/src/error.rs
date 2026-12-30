// Rust guideline compliant 2026-12-30
//! Classified Office conversion failures and their wire envelopes.

use serde_json::{Value, json};

/// The dsh `OfficeKitErrorCode` vocabulary (lowercase wire words).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfficeKitErrorCode {
    /// Source exceeds the input byte limit.
    InputTooLarge,
    /// Output or selection exceeds a byte/count/pixel limit.
    OutputTooLarge,
    /// The source cannot be opened as the declared document type.
    InvalidDocument,
    /// The engine cannot read the source or write the requested format.
    UnsupportedFormat,
    /// The engine produced an unreadable or incomplete output.
    InvalidOutput,
    /// The conversion exceeded its deadline.
    Timeout,
    /// The engine or service is unavailable.
    Unavailable,
    /// The engine failed without a more specific class.
    Failed,
    /// Admission reached a limit.
    Busy,
    /// The source changed after its read was authorized.
    SourceChanged,
    /// The engine rejected a selection.
    InvalidRequest,
}

impl OfficeKitErrorCode {
    /// The lowercase wire word (dsh `OfficeKitError.code`).
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::InputTooLarge => "input-too-large",
            Self::OutputTooLarge => "output-too-large",
            Self::InvalidDocument => "invalid-document",
            Self::UnsupportedFormat => "unsupported-format",
            Self::InvalidOutput => "invalid-output",
            Self::Timeout => "timeout",
            Self::Unavailable => "unavailable",
            Self::Failed => "failed",
            Self::Busy => "busy",
            Self::SourceChanged => "source-changed",
            Self::InvalidRequest => "invalid-request",
        }
    }
}

/// One classified conversion failure (dsh `OfficeKitError`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficeKitError {
    /// The classification code.
    pub code: OfficeKitErrorCode,
    /// The diagnostic message.
    pub message: String,
}

impl OfficeKitError {
    /// Builds one classified failure.
    #[must_use]
    pub fn new(code: OfficeKitErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// The `unavailable` classification.
    #[must_use]
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new(OfficeKitErrorCode::Unavailable, message)
    }

    /// The `busy` classification.
    #[must_use]
    pub fn busy(message: impl Into<String>) -> Self {
        Self::new(OfficeKitErrorCode::Busy, message)
    }

    /// The `invalid-request` classification.
    #[must_use]
    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(OfficeKitErrorCode::InvalidRequest, message)
    }

    /// The `source-changed` classification.
    #[must_use]
    pub fn source_changed(message: impl Into<String>) -> Self {
        Self::new(OfficeKitErrorCode::SourceChanged, message)
    }
}

impl std::fmt::Display for OfficeKitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.word(), self.message)
    }
}

impl std::error::Error for OfficeKitError {}

/// One service failure envelope: the classified Office failure or a
/// pass-through filesystem failure (the dsh `prepareInput` passthrough).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireError {
    /// The error class name (`OfficeKitError` or `FsError`).
    pub name: &'static str,
    /// The stable code (the lowercase Office code or the `FS_*` code).
    pub code: String,
    /// The diagnostic message.
    pub message: String,
}

impl WireError {
    /// Wraps one classified Office failure.
    #[must_use]
    pub fn office(error: &OfficeKitError) -> Self {
        Self {
            name: "OfficeKitError",
            code: error.code.word().to_owned(),
            message: error.message.clone(),
        }
    }

    /// Wraps one pass-through filesystem failure.
    #[must_use]
    pub fn fs(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            name: "FsError",
            code: code.into(),
            message: message.into(),
        }
    }

    /// The wire envelope `{error: {name, code, message}}`.
    #[must_use]
    pub fn envelope(&self) -> Value {
        json!({
            "error": {
                "name": self.name,
                "code": self.code,
                "message": self.message,
            }
        })
    }
}

impl WireError {
    /// Wraps one owned classified Office failure.
    #[must_use]
    pub fn from_office(error: &OfficeKitError) -> Self {
        Self::office(error)
    }
}

impl From<OfficeKitError> for WireError {
    fn from(error: OfficeKitError) -> Self {
        Self::office(&error)
    }
}
