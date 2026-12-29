// Rust guideline compliant 2026-12-29
//! The `apply_patch` tool schema tables (dsh `tool-fs`
//! `applyApplyPatchTool`).

use serde_json::{Value, json};

/// The `apply_patch` parameter table (dsh `applyApplyPatchTool`): the
/// required `input` string plus the escalation pair while the
/// composition confines.
#[must_use]
pub fn apply_patch_parameters(escalation: bool) -> Value {
    let (permissions, justification) = crate::fs_sandbox::schema_fields();
    let mut properties = serde_json::Map::new();
    properties.insert(
        "input".to_owned(),
        json!({
            "type": "string",
            "description": crate::tool_texts_v4::APPLY_PATCH_INPUT_TEXT,
        }),
    );
    if escalation {
        properties.insert("sandbox_permissions".to_owned(), permissions);
        properties.insert("justification".to_owned(), justification);
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": ["input"],
    })
}

/// The `apply_patch` output contract (the dsh `patchOutputSchema`).
#[must_use]
pub fn apply_patch_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "phase": { "type": "string", "const": "commit", "required": true },
            "cancelled": { "type": "boolean", "required": true },
            "operations": {
                "type": "array",
                "required": true,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "index": { "type": "integer", "required": true },
                        "kind": {
                            "type": "string",
                            "enum": ["add", "update", "delete", "move"],
                            "required": true,
                        },
                        "path": { "type": "string", "required": true },
                        "destination": { "type": "string" },
                        "patchLine": { "type": "integer", "required": true },
                        "status": {
                            "type": "string",
                            "enum": ["completed", "failed", "unknown", "skipped"],
                            "required": true,
                        },
                        "code": { "type": "string" },
                        "message": { "type": "string" },
                        "hunkLine": { "type": "integer" },
                        "changes": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "additionalProperties": false,
                                "properties": {
                                    "path": { "type": "string", "required": true },
                                    "before": {
                                        "required": true,
                                        "oneOf": [{ "type": "string" }, { "type": "null" }],
                                    },
                                    "after": {
                                        "required": true,
                                        "oneOf": [{ "type": "string" }, { "type": "null" }],
                                    },
                                },
                            },
                        },
                    },
                },
            },
            "affectedPaths": {
                "type": "array",
                "required": true,
                "items": { "type": "string" },
            },
        },
    })
}
