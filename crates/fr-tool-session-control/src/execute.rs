// Rust guideline compliant 2026-12-30
//! The `session_send_message` body (dsh `tool-session-control/src/index.ts`,
//! call-for-call): argument checks, archive/subagent refusals, target
//! activation, and the runtime-attributed steer delivery.

use serde_json::{Value, json};

/// The `SESSION_MESSAGE_SELF` failure code (dsh source-verbatim).
pub const CODE_SELF: &str = "SESSION_MESSAGE_SELF";
/// The `SESSION_MESSAGE_ARCHIVED` failure code (dsh source-verbatim).
pub const CODE_ARCHIVED: &str = "SESSION_MESSAGE_ARCHIVED";
/// The `SESSION_MESSAGE_SUBAGENT_OWNED` failure code (dsh source-verbatim).
pub const CODE_SUBAGENT_OWNED: &str = "SESSION_MESSAGE_SUBAGENT_OWNED";

/// One failed tool body: the wire body error envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyError {
    /// The harness error code, when the failure is coded.
    pub code: Option<String>,
    /// The error class name.
    pub name: String,
    /// The model-visible message.
    pub message: String,
}

impl BodyError {
    /// A `ToolArgsError` refusal (dsh `INVALID_ARGS`).
    #[must_use]
    pub fn args(message: impl Into<String>) -> Self {
        Self {
            code: Some("INVALID_ARGS".to_owned()),
            name: "ToolArgsError".to_owned(),
            message: message.into(),
        }
    }

    /// A `ToolContextUnavailableError` refusal.
    #[must_use]
    pub fn context_unavailable(message: impl Into<String>) -> Self {
        Self {
            code: Some("TOOL_CONTEXT_UNAVAILABLE".to_owned()),
            name: "ToolContextUnavailableError".to_owned(),
            message: message.into(),
        }
    }

    /// A `SessionMessageError` refusal.
    #[must_use]
    pub fn session_message(message: impl Into<String>, code: &str) -> Self {
        Self {
            code: Some(code.to_owned()),
            name: "SessionMessageError".to_owned(),
            message: message.into(),
        }
    }

    /// A `RemoteError` failure (the Session controller's stable codes).
    #[must_use]
    pub fn remote(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: Some(code.to_owned()),
            name: "RemoteError".to_owned(),
            message: message.into(),
        }
    }

    /// A plain failure.
    #[must_use]
    pub fn plain(message: impl Into<String>) -> Self {
        Self {
            code: None,
            name: "Error".to_owned(),
            message: message.into(),
        }
    }
}

/// Why the Session controller could not resolve a target Agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveFailure {
    /// The target is owned by subagent routing (`session/agent-busy`).
    SubagentOwned,
    /// The target Session does not exist (`session/not-found`).
    NotFound(String),
    /// Any other controller failure (`gateway/internal`).
    Internal(String),
}

/// The service seams the tool body composes.
pub trait ControlBackend {
    /// Activates or resolves the target Session's Agent (the dsh
    /// `sessionController.resolveAgent`): a live Agent resolves directly,
    /// a cold ordinary Session resumes through its stored route, and a
    /// subagent-owned Session refuses.
    ///
    /// # Errors
    ///
    /// The controller's failure classification.
    fn resolve_agent(&self, session_id: &str) -> Result<(), ResolveFailure>;

    /// The registry-global archived Session ids (`workspace#baseline`).
    ///
    /// # Errors
    ///
    /// The registry refusal text.
    fn archived_session_ids(&self) -> Result<Vec<String>, String>;

    /// Delivers one steer message to the target Agent's next-step inbox.
    ///
    /// # Errors
    ///
    /// The inbox write refusal text.
    fn steer(&self, session_id: &str, message: &Value) -> Result<(), String>;

    /// Whether the calling tool execution was aborted (the tools fabric's
    /// abort-state probe).
    fn aborted(&self, token: Option<u64>) -> bool;
}

/// Asserts the target is not archived (dsh `assertUnarchived`).
fn assert_unarchived(backend: &dyn ControlBackend, id: &str) -> Result<(), BodyError> {
    let archived = backend.archived_session_ids().map_err(BodyError::plain)?;
    if archived.iter().any(|candidate| candidate == id) {
        return Err(BodyError::session_message(
            format!("session \"{id}\" is archived; unarchive it before sending a message"),
            CODE_ARCHIVED,
        ));
    }
    Ok(())
}

/// The `session_send_message` body.
///
/// # Errors
///
/// A `ToolContextUnavailableError`, `ToolArgsError`,
/// `SessionMessageError`, `RemoteError`, or plain failure.
pub fn execute(
    backend: &dyn ControlBackend,
    args: &Value,
    caller: Option<&str>,
    token: Option<u64>,
) -> Result<Value, BodyError> {
    let Some(caller) = caller else {
        return Err(BodyError::context_unavailable(
            "session_send_message requires a calling agent",
        ));
    };
    let message_text = args
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if message_text.trim().is_empty() {
        return Err(BodyError::args("message must contain non-whitespace text"));
    }
    let id = args
        .get("session_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if id == caller {
        return Err(BodyError::session_message(
            "session_send_message requires another session",
            CODE_SELF,
        ));
    }
    assert_unarchived(backend, id)?;
    match backend.resolve_agent(id) {
        Ok(()) => {}
        Err(ResolveFailure::SubagentOwned) => {
            return Err(BodyError::session_message(
                format!("session \"{id}\" is not available to session_send_message"),
                CODE_SUBAGENT_OWNED,
            ));
        }
        Err(ResolveFailure::NotFound(message)) => {
            return Err(BodyError::remote("session/not-found", message));
        }
        Err(ResolveFailure::Internal(message)) => {
            return Err(BodyError::remote("gateway/internal", message));
        }
    }
    if backend.aborted(token) {
        return Err(BodyError {
            code: Some("ABORTED".to_owned()),
            name: "AbortError".to_owned(),
            message: "tool call aborted".to_owned(),
        });
    }
    assert_unarchived(backend, id)?;
    let message_id = uuid::Uuid::new_v4().to_string();
    let message = json!({
        "role": "user",
        "id": message_id,
        "content": [
            { "type": "text", "text": format!("Session {caller} sent a message: ") },
            { "type": "text", "text": message_text },
        ],
        "source": {
            "kind": "agent-message",
            "form": "relay",
            "senderSessionId": caller,
        },
    });
    backend.steer(id, &message).map_err(BodyError::plain)?;
    Ok(json!({ "message_id": message_id }))
}

#[cfg(test)]
mod tests;
