// Rust guideline compliant 2026-11-09
//! `/feedback`: one log-only feedback record (dsh `command-feedback`;
//! the anonymous-user line is omitted per PRD 19.1, 19.2 item 46).

use serde_json::json;

use crate::builtins::FEEDBACK_EVENT;
use crate::types::{CommandDefinition, CommandResult, Invocation};

/// The blank-input refusal (dsh verbatim).
pub const BLANK: &str = "Feedback text is required. Usage: /feedback <text>";

/// The `/feedback` command definition (the input is not logged as `args`).
#[must_use]
pub fn definition() -> CommandDefinition {
    CommandDefinition {
        definition_id: Some("fr-command-feedback".to_owned()),
        name: "feedback".to_owned(),
        description: "Record feedback about this session".to_owned(),
        hint: Some("<text>".to_owned()),
        attachments: false,
        record_input: false,
        handler: std::sync::Arc::new(handler),
    }
}

/// The `/feedback` handler.
fn handler(invocation: &Invocation<'_>) -> Result<CommandResult, String> {
    let text = invocation.raw_input.trim();
    if text.is_empty() {
        return Ok(CommandResult::error(BLANK));
    }
    invocation
        .host
        .append(invocation.agent, FEEDBACK_EVENT, json!({ "text": text }))?;
    Ok(CommandResult::success(format!(
        "Feedback recorded for session {}.",
        invocation.agent
    )))
}
