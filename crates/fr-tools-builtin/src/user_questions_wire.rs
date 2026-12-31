//! The question answerer wire-error mapper (the SDK endpoint claimed
//! error document `{"error": {code, message}}`).

use crate::user_questions::{Question, UserQuestionError};
use serde_json::Value;

/// The composed answerer face (the dsh waterfall; the alias keeps the
/// seam type named). The optional asking agent rides the call so wire
/// answerer endpoints can route by session (dsh `request.agent`).
pub type Answerer<'a> = &'a dyn Fn(Option<&str>, &[Question]) -> Result<Value, UserQuestionError>;

impl UserQuestionError {
    /// One claimed error returned by an answerer endpoint (the
    /// `{"error":{code,message}}` reply document; a known taxonomy code
    /// is preserved verbatim, an unknown code maps to `PROVIDER_ERROR`).
    #[must_use]
    pub fn from_wire(code: &str, message: String) -> Self {
        let code = match code {
            "EMPTY_QUESTIONS" => "EMPTY_QUESTIONS",
            "BAD_INTENT" => "BAD_INTENT",
            "CALLER_NOT_LIVE" => "CALLER_NOT_LIVE",
            "DELEGATED_CALLER" => "DELEGATED_CALLER",
            "NO_PROVIDER" => "NO_PROVIDER",
            "ASK_ABORTED" => "ASK_ABORTED",
            "ASK_CANCELLED" => "ASK_CANCELLED",
            "ASK_TIMED_OUT" => "ASK_TIMED_OUT",
            "BAD_TIMEOUT" => "BAD_TIMEOUT",
            "DUPLICATE_WAIT" => "DUPLICATE_WAIT",
            "BAD_ANSWER" => "BAD_ANSWER",
            "REPLY_QUEUED" => "REPLY_QUEUED",
            "REPLY_REFUSED" => "REPLY_REFUSED",
            _ => "PROVIDER_ERROR",
        };
        Self { message, code }
    }
}
