// Rust guideline compliant 2026-12-30
//! The `session_send_message` model-facing description, parameter schema
//! and output contract (dsh `tool-session-control/src/index.ts`,
//! catalog-verbatim).

use serde_json::{Value, json};

/// The tool description (dsh source-verbatim).
pub const DESCRIPTION: &str = "Send a message to an independent session. Use this tool only when the user explicitly asks you to send a message to another session.";

/// The parameter schema (dsh catalog-verbatim).
#[must_use]
pub fn parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "session_id": {
                "type": "string",
                "description": "The target session ID.",
            },
            "message": {
                "type": "string",
                "description": "Nonblank message to deliver.",
            },
        },
        "required": ["session_id", "message"],
    })
}

/// The output contract (dsh `output.schema` verbatim).
#[must_use]
pub fn output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "message_id": { "type": "string" },
        },
        "required": ["message_id"],
    })
}

#[cfg(test)]
mod tests;
