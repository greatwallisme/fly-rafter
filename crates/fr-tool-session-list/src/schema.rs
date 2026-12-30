// Rust guideline compliant 2026-12-30
//! The two tools' model-facing descriptions, parameter schemas and output
//! contracts (dsh `tool-session-list/src/index.ts`, catalog-verbatim).

use serde_json::{Value, json};

/// The `list_workspace` description (dsh source-verbatim).
pub const LIST_WORKSPACE_DESCRIPTION: &str = "List workspaces in registry order, including empty workspaces. Returns IDs, titles, paths, and creation and update times.";

/// The `list_session` description (dsh source-verbatim).
pub const LIST_SESSION_DESCRIPTION: &str = "List non-subagent sessions by latest human prompt time, newest first, then by ID. Returns IDs, available titles, and ISO creation and update times. Missing activity metadata uses creation time; unavailable titles are null.";

/// The shared `limit` parameter description (dsh source-verbatim).
pub const LIMIT_DESCRIPTION: &str = "Maximum entries to return, from 1 to 100. Defaults to 20.";

/// The shared `offset` parameter description (dsh source-verbatim).
pub const OFFSET_DESCRIPTION: &str = "Number of matching entries to skip. Defaults to 0.";

/// The `list_session` `workspace_id` description (dsh source-verbatim).
pub const WORKSPACE_ID_DESCRIPTION: &str = "Workspace ID from list_workspace. Lists only its member sessions. Omit to list sessions in every workspace and outside all workspaces.";

/// The `list_session` `archived` description (dsh source-verbatim).
pub const ARCHIVED_DESCRIPTION: &str = "Return only archived sessions when true, otherwise only unarchived sessions. Defaults to false.";

/// The `list_workspace` parameter schema.
#[must_use]
pub fn list_workspace_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "limit": { "type": "integer", "description": LIMIT_DESCRIPTION },
            "offset": { "type": "integer", "description": OFFSET_DESCRIPTION },
        },
    })
}

/// The `list_session` parameter schema.
#[must_use]
pub fn list_session_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "workspace_id": { "type": "string", "description": WORKSPACE_ID_DESCRIPTION },
            "archived": { "type": "boolean", "description": ARCHIVED_DESCRIPTION },
            "limit": { "type": "integer", "description": LIMIT_DESCRIPTION },
            "offset": { "type": "integer", "description": OFFSET_DESCRIPTION },
        },
    })
}

/// The `list_workspace` output contract (dsh `output.schema` verbatim).
#[must_use]
pub fn list_workspace_output_schema() -> Value {
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "workspace_id": { "type": "string" },
                "title": { "type": "string" },
                "path": { "type": "string" },
                "created_at": {
                    "type": "string",
                    "description": "ISO 8601 creation time.",
                },
                "updated_at": {
                    "type": "string",
                    "description": "ISO 8601 update time.",
                },
            },
            "required": ["workspace_id", "title", "path", "created_at", "updated_at"],
        },
    })
}

/// The `list_session` output contract (dsh `output.schema` verbatim).
#[must_use]
pub fn list_session_output_schema() -> Value {
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "session_id": { "type": "string" },
                "title": {
                    "oneOf": [{ "type": "string" }, { "type": "null" }],
                },
                "created_at": {
                    "type": "string",
                    "description": "ISO 8601 creation time.",
                },
                "updated_at": {
                    "type": "string",
                    "description": "ISO 8601 latest human prompt time, or creation time when unavailable.",
                },
            },
            "required": ["session_id", "title", "created_at", "updated_at"],
        },
    })
}

#[cfg(test)]
mod tests;
